//! What Sonari keeps pages from asking for: trackers and ads. The lists are written in the filter
//! syntax EasyList, EasyPrivacy and uBlock Origin use; here they become the rules the engine's own
//! blocker takes (Chromium's declarative net requests), and what tells whether an address that was
//! stopped is one of theirs.
//!
//! What the engine's rules cannot say is left out: a filter is taken whole or not at all, never
//! made wider than it was written. None ever stops a page itself, only what the page asks for.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde_json::{Value, json};

use super::fedcm::site_host;
use super::lists::{List, lines, options, taken_back};

/// The kinds of request a filter names, and the engine's names for them.
const KINDS: [(&str, &str); 16] = [
    ("script", "script"),
    ("image", "image"),
    ("stylesheet", "stylesheet"),
    ("css", "stylesheet"),
    ("object", "object"),
    ("xmlhttprequest", "xmlhttprequest"),
    ("xhr", "xmlhttprequest"),
    ("subdocument", "sub_frame"),
    ("frame", "sub_frame"),
    ("ping", "ping"),
    ("beacon", "ping"),
    ("websocket", "websocket"),
    ("media", "media"),
    ("font", "font"),
    ("other", "other"),
    ("object-subrequest", "object"),
];

/// Files that do nothing, or say what a page wants to hear, by the names filters give them. They
/// are uBlock Origin's (GPL-3.0-or-later).
const STAND_INS: [(&str, &str); 63] = [
    ("1x1.gif", "1x1.gif"),
    ("1x1-transparent.gif", "1x1.gif"),
    ("2x2.png", "2x2.png"),
    ("2x2-transparent.png", "2x2.png"),
    ("3x2.png", "3x2.png"),
    ("3x2-transparent.png", "3x2.png"),
    ("32x32.png", "32x32.png"),
    ("32x32-transparent.png", "32x32.png"),
    ("abp-resource:blank-js", "noop.js"),
    ("abp-resource:blank-mp3", "noop-0.1s.mp3"),
    ("abp-resource:blank-mp4", "noop-1s.mp4"),
    ("adthrive_abd.js", "adthrive_abd.js"),
    ("amazon_ads.js", "amazon_ads.js"),
    ("amazon_apstag.js", "amazon_apstag.js"),
    ("ampproject_v0.js", "ampproject_v0.js"),
    ("ampproject.org/v0.js", "ampproject_v0.js"),
    ("chartbeat.js", "chartbeat.js"),
    ("doubleclick_instream_ad_status.js", "doubleclick_instream_ad_status.js"),
    ("doubleclick.net/instream/ad_status.js", "doubleclick_instream_ad_status.js"),
    ("fingerprint2.js", "fingerprint2.js"),
    ("fingerprint3.js", "fingerprint3.js"),
    ("freestar_pubfig.js", "freestar_pubfig.js"),
    ("fuckadblock.js-3.2.0", "nofab.js"),
    ("google-analytics_analytics.js", "google-analytics_analytics.js"),
    ("google-analytics.com/analytics.js", "google-analytics_analytics.js"),
    ("google-analytics_ga.js", "google-analytics_ga.js"),
    ("google-analytics.com/ga.js", "google-analytics_ga.js"),
    ("google-ima.js", "google-ima.js"),
    ("google-ima-dai.js", "google-ima-dai.js"),
    ("googlesyndication_adsbygoogle.js", "googlesyndication_adsbygoogle.js"),
    ("googlesyndication.com/adsbygoogle.js", "googlesyndication_adsbygoogle.js"),
    ("googletagmanager_gtm.js", "googletagmanager_gtm.js"),
    ("googletagmanager.com/gtm.js", "googletagmanager_gtm.js"),
    ("googletagservices_gpt.js", "googletagservices_gpt.js"),
    ("googletagservices.com/gpt.js", "googletagservices_gpt.js"),
    ("hd-main.js", "hd-main.js"),
    ("nitropay_ads.js", "nitropay_ads.js"),
    ("nobab2.js", "nobab2.js"),
    ("nofab.js", "nofab.js"),
    ("noop-0.1s.mp3", "noop-0.1s.mp3"),
    ("noopmp3-0.1s", "noop-0.1s.mp3"),
    ("noop-0.5s.mp3", "noop-0.5s.mp3"),
    ("noop-1s.mp4", "noop-1s.mp4"),
    ("noopmp4-1s", "noop-1s.mp4"),
    ("noop.css", "noop.css"),
    ("noop.html", "noop.html"),
    ("noopframe", "noop.html"),
    ("noop.js", "noop.js"),
    ("noopjs", "noop.js"),
    ("noop.json", "noop.json"),
    ("noop.txt", "noop.txt"),
    ("nooptext", "noop.txt"),
    ("noopvast-2.0", "noop-vast2.xml"),
    ("noopvast-3.0", "noop-vast3.xml"),
    ("noopvast-4.0", "noop-vast4.xml"),
    ("noopvmap-1.0", "noop-vmap1.xml"),
    ("outbrain-widget.js", "outbrain-widget.js"),
    ("popads.js", "popads.js"),
    ("popads.net.js", "popads.js"),
    ("popads-dummy.js", "popads-dummy.js"),
    ("prebid-ads.js", "prebid-ads.js"),
    ("scorecardresearch_beacon.js", "scorecardresearch_beacon.js"),
    ("scorecardresearch.com/beacon.js", "scorecardresearch_beacon.js"),
];

/// The files the rules may answer with, each once.
pub fn stand_ins() -> BTreeSet<&'static str> {
    STAND_INS.iter().map(|(_, file)| *file).collect()
}

/// Where a filter names a site by its name alone (`shop.*`), the ends it most often has. The
/// engine's rules want whole names.
const ENDS: [&str; 44] = [
    "com", "net", "org", "io", "co", "to", "me", "tv", "cc", "xyz", "info", "app", "site", "online", "live", "ws", "is", "li",
    "se", "ru", "fr", "de", "es", "it", "pl", "nl", "in", "pro", "top", "club", "fun", "one", "lol", "vip", "biz", "us", "eu",
    "ph", "vn", "gg", "com.br", "co.uk", "com.mx", "com.ar",
];

/// Hosts so often asked for that a page may look whether they answer. Where the lists stop them,
/// they may be answered with a file that does nothing.
const BAIT: [&str; 12] = [
    "adnxs.com",
    "adsafeprotected.com",
    "amazon-adsystem.com",
    "criteo.com",
    "doubleclick.net",
    "google-analytics.com",
    "googleadservices.com",
    "googlesyndication.com",
    "googletagmanager.com",
    "googletagservices.com",
    "pubmatic.com",
    "rubiconproject.com",
];

/// Which wins when several rules speak of one request.
const LEAST: u32 = 1;
const BLOCK: u32 = 2;
const ALLOW: u32 = 4;
const IMPORTANT: u32 = 5;
const SITE: u32 = 7;

/// What a filter does with a request.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Does {
    Block,
    Allow,
    /// Answers it with a file of [`STAND_INS`], so the page misses nothing.
    StandIn(&'static str),
    /// Sends it without these of the names after its `?`; without any of them when none is named.
    Strip(BTreeSet<String>),
    /// Adds a policy, in a header of this name, to those the page came with.
    Policy(&'static str, String),
    /// An exception to the last two, and to nothing else.
    Leave,
}

/// What of a page's requests a filter is about.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Scope {
    /// Only requests to another site than the page's (true), or only to its own (false).
    third_party: Option<bool>,
    kinds: BTreeSet<&'static str>,
    not_kinds: BTreeSet<&'static str>,
    /// The sites whose pages it is about, and those it is not about.
    on: BTreeSet<String>,
    not_on: BTreeSet<String>,
    /// The hosts it is about, besides what its address says.
    to: BTreeSet<String>,
    not_to: BTreeSet<String>,
    methods: BTreeSet<String>,
    match_case: bool,
    /// It wins over exceptions.
    important: bool,
    /// An exception for whole pages.
    page: bool,
}

/// One filter of a list.
#[derive(Clone, Debug, PartialEq)]
struct Filter<'a> {
    does: Does,
    pattern: &'a str,
    scope: Scope,
    /// It is about what pages ask for, about the windows they open, or both.
    requests: bool,
    windows: bool,
    /// It only changes what is done with a request another filter stops.
    if_stopped: bool,
}

/// A name the engine takes as a domain.
fn domain(name: &str) -> Option<String> {
    let name = name.trim().to_ascii_lowercase();
    let fits = name.contains('.')
        && !name.starts_with('.')
        && !name.ends_with('.')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'));
    fits.then_some(name)
}

/// The sites an option names, into those it is about and those it is not. None when it says less
/// than was written.
fn sites(named: &str, on: &mut BTreeSet<String>, not_on: &mut BTreeSet<String>) -> Option<()> {
    let before = (on.len(), not_on.len());
    for site in named.split('|') {
        let (out, site) = site.strip_prefix('~').map_or((false, site), |rest| (true, rest));
        // One site it cannot name would make an exclusion wider, or a list narrower: only the
        // second is safe to leave out.
        match (domain(site), site.strip_suffix(".*")) {
            (Some(site), _) => _ = if out { &mut *not_on } else { &mut *on }.insert(site),
            (None, Some(name)) if !out => on.extend(ENDS.iter().filter_map(|end| domain(&format!("{name}.{end}")))),
            (None, _) if out => return None,
            _ => {}
        }
    }
    (before != (on.len(), not_on.len())).then_some(())
}

/// Reads the options after a filter's `$` into `f`; none when it has one the engine's rules lack.
fn scope(options: &str, f: &mut Filter<'_>) -> Option<()> {
    let allow = f.does == Does::Allow;
    let (mut pages, mut everything) = (false, false);
    for option in options.split(',').map(str::trim).filter(|o| !o.is_empty()) {
        let (not, name) = option.strip_prefix('~').map_or((false, option), |rest| (true, rest));
        let (name, said) = name.split_once('=').map_or((name, None), |(name, said)| (name, Some(said)));
        match (name, said) {
            ("third-party" | "3p", _) => f.scope.third_party = Some(!not),
            ("first-party" | "1p", _) => f.scope.third_party = Some(not),
            ("match-case", _) => f.scope.match_case = !not,
            ("important", _) => f.scope.important = true,
            ("document" | "doc", _) => pages = !not,
            ("popup" | "popunder", _) if !not => f.windows = true,
            ("all", _) => (everything, f.windows) = (true, true),
            // It tells the reader why.
            ("reason", _) => {}
            (name, _) if name.bytes().all(|b| b == b'_') => {}
            ("domain" | "from", Some(named)) => sites(named, &mut f.scope.on, &mut f.scope.not_on)?,
            ("to", Some(named)) => sites(named, &mut f.scope.to, &mut f.scope.not_to)?,
            ("denyallow", Some(named)) => {
                let mut none = BTreeSet::new();
                sites(named, &mut f.scope.not_to, &mut none)?;
                none.is_empty().then_some(())?;
            }
            ("method", Some(named)) if !named.contains('~') => f.scope.methods = named.split('|').map(str::to_ascii_lowercase).collect(),
            ("redirect" | "redirect-rule" | "rewrite", said) => {
                f.if_stopped = name == "redirect-rule";
                // How it ranks among others of its like comes after a last `:`.
                let said = said.unwrap_or_default();
                let file = said.rsplit_once(':').filter(|(_, rank)| rank.parse::<i32>().is_ok()).map_or(said, |(file, _)| file);
                match STAND_INS.iter().find(|(theirs, _)| *theirs == file) {
                    // Without its file it only stops the request, and is still stopped.
                    _ if allow => return None,
                    Some((_, file)) => f.does = Does::StandIn(file),
                    None if f.if_stopped => return None,
                    None => {}
                }
            }
            ("removeparam", said) => {
                let said = said.unwrap_or_default();
                if said.starts_with(['/', '~', '|']) && !allow {
                    return None;
                }
                f.does = if allow { Does::Leave } else { Does::Strip(Some(said).filter(|s| !s.is_empty()).map(str::to_string).into_iter().collect()) };
            }
            ("csp" | "permissions", said) => {
                let header = if name == "csp" { "content-security-policy" } else { "permissions-policy" };
                f.does = match said.filter(|_| !allow) {
                    _ if allow => Does::Leave,
                    // A page must not be made to tell anyone what it was kept from.
                    Some(said) if !said.contains("report") => Does::Policy(header, said.replace('|', ", ")),
                    _ => return None,
                };
            }
            (name, None) => {
                let (_, kind) = KINDS.iter().find(|(theirs, _)| *theirs == name)?;
                if not { &mut f.scope.not_kinds } else { &mut f.scope.kinds }.insert(kind);
            }
            _ => return None,
        }
    }
    let kinds = &mut f.scope.kinds;
    if everything {
        kinds.clear();
    }
    match f.does {
        // Only an exception speaks of whole pages.
        Does::Allow => {
            f.scope.page = pages;
            f.requests = pages || !kinds.is_empty() || !f.windows;
        }
        // These are about pages too, unless they say otherwise.
        Does::Strip(_) | Does::Policy(..) | Does::Leave => {
            f.scope.not_kinds.is_empty().then_some(())?;
            if kinds.is_empty() && !pages {
                kinds.insert("sub_frame");
                if matches!(f.does, Does::Strip(_)) {
                    kinds.extend(["script", "image", "media", "xmlhttprequest", "ping", "other"]);
                }
                pages = true;
            }
            if pages {
                kinds.insert("main_frame");
            }
        }
        Does::Block | Does::StandIn(_) => {
            // Only the page itself, or only the windows it opens.
            f.requests = everything || !kinds.is_empty() || !(pages || f.windows);
        }
    }
    // The engine takes one or the other.
    (f.scope.kinds.is_empty() || f.scope.not_kinds.is_empty()).then_some(())
}

/// Whether `pattern` is about any address.
fn bare(pattern: &str) -> bool {
    pattern.trim_matches(['*', '|', '^']).is_empty()
}

/// Reads one line; none for a rule about a page's looks, or what the engine lacks.
fn filter(line: &str) -> Option<Filter<'_>> {
    let line = line.trim();
    if line.is_empty() || line.starts_with(['!', '[', '#']) || ["##", "#@#", "#?#", "#$#", "#%#", "#@?#", "#@$#"].iter().any(|m| line.contains(m)) {
        return None;
    }
    let (allow, rest) = line.strip_prefix("@@").map_or((false, line), |rest| (true, rest));
    let (pattern, options) = options(rest);
    let regex = pattern.len() > 1 && pattern.starts_with('/') && pattern.ends_with('/');
    if regex || !pattern.is_ascii() || pattern.starts_with("||*") || pattern.contains(' ') {
        return None;
    }
    let does = if allow { Does::Allow } else { Does::Block };
    let mut f = Filter { does, pattern, scope: Scope::default(), requests: true, windows: false, if_stopped: false };
    scope(options, &mut f)?;
    let about = |f: &Filter<'_>| !bare(pattern) || !f.scope.on.is_empty() || matches!(f.does, Does::Strip(_) | Does::Leave);
    ((f.requests || f.windows) && about(&f)).then_some(f)
}

/// The filters of `lists`, without those the lists take back.
fn filters<'a>(lists: &[List<'a>]) -> Vec<Filter<'a>> {
    let back = taken_back(lists);
    lists.iter().flat_map(|list| lines(list.text)).filter(|line| !back.contains(*line)).filter_map(filter).collect()
}

/// The domain of a filter that is about all of one: `||name^`.
fn whole_domain(pattern: &str) -> Option<String> {
    domain(pattern.strip_prefix("||")?.strip_suffix('^')?)
}

/// The host a filter begins with, and nothing of the host after it left open.
fn anchored_host(pattern: &str) -> Option<&str> {
    let rest = pattern.strip_prefix("||")?;
    let end = rest.find(['/', '^', '?', ':'])?;
    let host = &rest[..end];
    (!host.contains('*') && host.contains('.')).then_some(host)
}

fn names<T: AsRef<str>>(set: impl IntoIterator<Item = T>) -> Vec<Value> {
    set.into_iter().map(|name| Value::from(name.as_ref())).collect()
}

/// The condition `scope` puts on a rule.
fn condition(scope: &Scope) -> serde_json::Map<String, Value> {
    let mut c = serde_json::Map::new();
    if let Some(third) = scope.third_party {
        c.insert("domainType".into(), if third { "thirdParty" } else { "firstParty" }.into());
    }
    if scope.page {
        c.insert("resourceTypes".into(), json!(["main_frame", "sub_frame"]));
    } else if !scope.kinds.is_empty() {
        c.insert("resourceTypes".into(), names(&scope.kinds).into());
    } else if !scope.not_kinds.is_empty() {
        // Naming what it is not about brings the page itself back in: it is kept out by name.
        let mut out = names(&scope.not_kinds);
        out.push("main_frame".into());
        c.insert("excludedResourceTypes".into(), out.into());
    }
    for (name, all) in [
        ("initiatorDomains", &scope.on),
        ("excludedInitiatorDomains", &scope.not_on),
        ("requestDomains", &scope.to),
        ("excludedRequestDomains", &scope.not_to),
        ("requestMethods", &scope.methods),
    ] {
        if !all.is_empty() {
            c.insert(name.into(), names(all).into());
        }
    }
    if scope.match_case {
        c.insert("isUrlFilterCaseSensitive".into(), true.into());
    }
    c
}

/// How a rule that does this ranks, and what it says it does.
fn action(does: &Does, scope: &Scope) -> (u32, Value) {
    let block = if scope.important { IMPORTANT } else { BLOCK };
    match does {
        Does::Block => (block, json!({"type": "block"})),
        Does::Allow if scope.page => (ALLOW, json!({"type": "allowAllRequests"})),
        Does::Allow => (ALLOW, json!({"type": "allow"})),
        // Above what only stops, or it would never be seen.
        Does::StandIn(file) => (block + 1, json!({"type": "redirect", "redirect": {"extensionPath": format!("/{STAND_IN_FOLDER}/{file}")}})),
        Does::Strip(gone) if gone.is_empty() => (LEAST, json!({"type": "redirect", "redirect": {"transform": {"query": ""}}})),
        Does::Strip(gone) => (LEAST, json!({"type": "redirect", "redirect": {"transform": {"queryTransform": {"removeParams": names(gone)}}}})),
        Does::Policy(header, said) => {
            (LEAST, json!({"type": "modifyHeaders", "responseHeaders": [{"header": header, "operation": "append", "value": said}]}))
        }
        Does::Leave => (LEAST, json!({"type": "allow"})),
    }
}

/// `lists` as the engine's rules, in JSON. The filters about whole domains (most of them) share a
/// rule for each scope, so the engine has few rules to go through.
pub fn rules(lists: &[List<'_>]) -> String {
    let all = filters(lists);
    // The hosts stopped whole, whatever is asked of them.
    let whole: HashSet<String> = all
        .iter()
        .filter(|f| f.does == Does::Block && f.requests)
        .filter(|f| f.scope == Scope { third_party: f.scope.third_party, ..Scope::default() })
        .filter_map(|f| whole_domain(f.pattern))
        .collect();
    let stopped = |host: &str| above(host).any(|name| whole.contains(name));

    let mut domains: BTreeMap<(Does, Scope), BTreeSet<String>> = BTreeMap::new();
    let mut strips: BTreeMap<(&str, Scope), BTreeSet<String>> = BTreeMap::new();
    let mut seen = HashSet::new();
    let mut rules = Vec::new();
    let mut add = |does: &Does, scope: &Scope, condition: serde_json::Map<String, Value>| {
        let (priority, action) = action(does, scope);
        let id = rules.len() + 1;
        rules.push(json!({"id": id, "priority": priority, "action": action, "condition": condition}));
    };
    for mut f in all.into_iter().filter(|f| f.requests) {
        if f.if_stopped {
            // The engine cannot tell whether another rule stops it: only where that is certain.
            if bare(f.pattern) && f.scope.to.is_empty() {
                f.scope.to = BAIT.into_iter().filter(|host| stopped(host)).map(str::to_string).collect();
            }
            let certain = if bare(f.pattern) { f.scope.to.iter().all(|host| stopped(host)) } else { anchored_host(f.pattern).is_some_and(stopped) };
            if !certain || (bare(f.pattern) && f.scope.to.is_empty()) {
                continue;
            }
        }
        if let Some(name) = whole_domain(f.pattern).filter(|_| f.scope.to.is_empty()) {
            domains.entry((f.does, f.scope)).or_default().insert(name);
            continue;
        }
        if let Does::Strip(gone) = &f.does
            && !gone.is_empty()
        {
            strips.entry((f.pattern, f.scope)).or_default().extend(gone.iter().cloned());
            continue;
        }
        let mut c = condition(&f.scope);
        // One about any address says so by not naming any: the engine takes no empty name.
        if !bare(f.pattern) {
            c.insert("urlFilter".into(), f.pattern.into());
        }
        if seen.insert((f.does.clone(), f.pattern, f.scope.clone())) {
            add(&f.does, &f.scope, c);
        }
    }
    for ((pattern, scope), gone) in strips {
        let mut c = condition(&scope);
        if !bare(pattern) {
            c.insert("urlFilter".into(), pattern.into());
        }
        add(&Does::Strip(gone), &scope, c);
    }
    for ((does, scope), names_of) in &domains {
        let mut c = condition(scope);
        c.insert("requestDomains".into(), names(names_of).into());
        add(does, scope, c);
    }
    Value::from(rules).to_string()
}

/// The folder the rules look for [`stand_ins`] in.
pub const STAND_IN_FOLDER: &str = "stand-ins";

/// The rules that let the pages of `sites` load everything, in JSON. A site is named as the
/// settings name it: its host, and port when it has one, with or without `www.`.
pub fn exceptions(sites: &[String]) -> String {
    let named = sites.iter().filter(|site| !site.is_empty() && site.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'*' | b'^' | b'|')));
    let starts = ["|https://", "|http://", "|https://www.", "|http://www."];
    let filters = named.flat_map(|site| starts.map(|start| format!("{start}{site}^")));
    let rules: Vec<Value> = filters
        .enumerate()
        .map(|(n, filter)| {
            json!({
                "id": n + 1,
                "priority": SITE,
                "action": {"type": "allowAllRequests"},
                "condition": {"urlFilter": filter, "resourceTypes": ["main_frame"]},
            })
        })
        .collect();
    Value::from(rules).to_string()
}

/// FNV-1a: a list's names as numbers take a third of the room.
fn hash(name: &str) -> u64 {
    name.bytes().fold(0xCBF2_9CE4_8422_2325, |h, b| (h ^ u64::from(b.to_ascii_lowercase())).wrapping_mul(0x0100_0000_01B3))
}

/// A request that is asked about.
struct Asked<'a> {
    host: &'a str,
    /// The address of the page, its host, and whether that is another site than the request's.
    page: &'a str,
    on: &'a str,
    third_party: bool,
    /// The engine's name for what kind of request it is; none for a window.
    kind: Option<&'a str>,
}

/// Whether filter `f` is about the request, in all it says besides the address.
fn speaks_of(f: &Filter<'_>, asked: &Asked<'_>) -> bool {
    let scope = &f.scope;
    let under = |host: &str, sites: &BTreeSet<String>| above(host).any(|name| sites.contains(name));
    let of_kind =
        |kind: &str| scope.page || ((scope.kinds.is_empty() || scope.kinds.contains(kind)) && !scope.not_kinds.contains(kind));
    scope.third_party.is_none_or(|third| third == asked.third_party)
        && (scope.on.is_empty() || under(asked.on, &scope.on))
        && !under(asked.on, &scope.not_on)
        && (scope.to.is_empty() || under(asked.host, &scope.to))
        && !under(asked.host, &scope.not_to)
        // How it is asked for is not told here.
        && scope.methods.is_empty()
        && asked.kind.is_none_or(of_kind)
        && (!scope.page || matches(f.pattern, asked.page))
}

/// Filters, found by what an address has in it instead of tried one by one.
#[derive(Debug, Default)]
struct Shelf(Vec<Kept>);

/// Where a filter is in the lines [`Trackers`] keeps, how long its pattern is, and by what it is
/// found, as a number: the host its addresses begin with, or four letters in a row they have. One
/// that says neither is found by the sites it is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Kept {
    number: u32,
    at: u32,
    long: u32,
}

/// The numbers of those with nothing to find them by, and of those about whole pages: they are
/// asked of the page's address, not of the request's.
const NEITHER: u32 = 0;
const PAGES: u32 = 1;

fn number(name: &str) -> u32 {
    (hash(name) as u32).max(PAGES + 1)
}

/// What the filters about a request to `host` for `url`, by a page of `on`, may be found by.
fn numbers(url: &str, host: &str, on: Option<&str>) -> Vec<u32> {
    let mut out: Vec<u32> = [NEITHER, PAGES].into_iter().chain(above(host).map(number)).chain(fours(url)).collect();
    for name in on.into_iter().flat_map(above) {
        out.push(number(name));
        // A site may be named without its end, of one part or two: `shop.*`.
        let ends = [name.rsplit_once('.'), name.rsplit_once('.').and_then(|(rest, _)| rest.rsplit_once('.'))];
        out.extend(ends.into_iter().flatten().map(|(name, _)| number(&format!("{name}.*"))));
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// The sites `options` say a filter is about, as they are written.
fn written_sites(options: &str) -> impl Iterator<Item = &str> {
    let named = options.split(',').filter_map(|o| o.trim().strip_prefix("domain=").or_else(|| o.trim().strip_prefix("from=")));
    named.flat_map(|sites| sites.split('|')).filter(|site| !site.starts_with('~'))
}

/// Each four letters in a row of `text`, as numbers. Signs that stand for others are no letters.
fn fours(text: &str) -> impl Iterator<Item = u32> {
    let four = |w: &[u8]| (!w.iter().any(|b| matches!(b, b'*' | b'^' | b'|'))).then(|| [0, 1, 2, 3].map(|n| w[n].to_ascii_lowercase()));
    text.as_bytes().windows(4).filter_map(four).map(u32::from_le_bytes)
}

impl Kept {
    fn pattern(self, lines: &str) -> &str {
        let line = &lines[self.at as usize..];
        &line.strip_prefix("@@").unwrap_or(line)[..self.long as usize]
    }
}

impl Shelf {
    /// Adds the filter `f`, whose line begins at `at` and has these `options`.
    fn put(&mut self, f: &Filter<'_>, at: u32, options: &str) {
        let kept = |number: u32| Kept { number, at, long: f.pattern.len() as u32 };
        if f.scope.page {
            self.0.push(kept(PAGES));
        } else if let Some(host) = anchored_host(f.pattern) {
            self.0.push(kept(number(host)));
        } else if fours(f.pattern).next().is_none() && !f.scope.on.is_empty() {
            self.0.extend(written_sites(options).map(|site| kept(number(site))));
        } else {
            self.0.push(kept(NEITHER));
        }
    }

    /// Gives those with no host the four letters the fewest others have, and puts all in order.
    fn settle(&mut self, lines: &str) {
        let mut have: HashMap<u32, u32> = HashMap::new();
        for four in self.0.iter().filter(|kept| kept.number == NEITHER).flat_map(|kept| fours(kept.pattern(lines))) {
            *have.entry(four).or_default() += 1;
        }
        for kept in self.0.iter_mut().filter(|kept| kept.number == NEITHER) {
            kept.number = fours(kept.pattern(lines)).min_by_key(|four| have[four]).unwrap_or(NEITHER);
        }
        self.0.sort_unstable();
        self.0.shrink_to_fit();
    }

    /// The first filter of `lines` that may be about `url`, by its `numbers`, and that `fits`. Only
    /// those whose address is right are read whole.
    fn find<'k>(&self, lines: &'k str, url: &str, numbers: &[u32], fits: impl Fn(&Filter<'k>, u32) -> bool) -> Option<Filter<'k>> {
        numbers.iter().find_map(|number| {
            let from = self.0.partition_point(|kept| kept.number < *number);
            self.0[from..].iter().take_while(|kept| kept.number == *number).find_map(|kept| {
                if *number != PAGES && !matches(kept.pattern(lines), url) {
                    return None;
                }
                filter(lines[kept.at as usize..].split('\n').next()?).filter(|f| fits(f, kept.at))
            })
        })
    }
}

/// Tells the addresses some lists stop.
#[derive(Debug, Default)]
pub struct Trackers {
    /// The domains that are stopped whole, as [`mark`] tells them and in order: to every page (most
    /// of the lists), and to those of other sites.
    everywhere: Vec<u64>,
    elsewhere: Vec<u64>,
    /// The filters with more to say, a line each and as they were written: those of the lists of
    /// ads begin at `ads`.
    lines: String,
    ads: u32,
    stopped: Shelf,
    /// Those answered with a file.
    answered: Shelf,
    spared: Shelf,
    /// The windows a page may not open, and those it may all the same.
    windows: Shelf,
    windows_spared: Shelf,
}

/// A request that is to be stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stop<'u> {
    pub host: &'u str,
    /// One of [`stand_ins`], to answer it with.
    pub file: Option<&'static str>,
}

/// Whose an address that was stopped is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Whose<'u> {
    pub host: &'u str,
    /// Only the lists of ads know it; no list of trackers does.
    pub ad: bool,
}

/// A domain as a number, whose last bit says that a list of ads has it.
fn mark(name: &str, ad: bool) -> u64 {
    hash(name) & !1 | u64::from(ad)
}

/// Whether `name` is one of `sorted`, and then whether only as an ad's.
fn has(sorted: &[u64], name: &str) -> Option<bool> {
    let first = sorted.get(sorted.partition_point(|theirs| *theirs < mark(name, false)))?;
    (first & !1 == mark(name, false)).then_some(first & 1 == 1)
}

/// `host`, then each domain it is under.
fn above(host: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(host), |name| name.split_once('.').map(|(_, up)| up).filter(|up| up.contains('.')))
}

impl Trackers {
    pub fn read(lists: &[List<'_>]) -> Self {
        let mut out = Self::default();
        let back = taken_back(lists);
        for ad in [false, true] {
            out.ads = out.lines.len() as u32;
            for line in lists.iter().filter(|list| list.ads == ad).flat_map(|list| lines(list.text)).filter(|line| !back.contains(*line)) {
                if let Some(f) = filter(line) {
                    out.put(line.trim(), &f, ad);
                }
            }
        }
        for sorted in [&mut out.everywhere, &mut out.elsewhere] {
            sorted.sort_unstable();
            sorted.dedup();
            sorted.shrink_to_fit();
        }
        for shelf in [&mut out.stopped, &mut out.answered, &mut out.spared, &mut out.windows, &mut out.windows_spared] {
            shelf.settle(&out.lines);
        }
        out.lines.shrink_to_fit();
        out
    }

    fn put(&mut self, line: &str, f: &Filter<'_>, ad: bool) {
        let third_party = f.scope.third_party;
        if f.requests && !f.windows && f.does == Does::Block && f.scope == (Scope { third_party, ..Scope::default() }) {
            let whole = match third_party {
                None => Some(&mut self.everywhere),
                Some(true) => Some(&mut self.elsewhere),
                Some(false) => None,
            };
            if let (Some(all), Some(name)) = (whole, whole_domain(f.pattern)) {
                all.push(mark(&name, ad));
                return;
            }
        }
        let at = self.lines.len() as u32;
        let windows = f.windows.then_some(if f.does == Does::Allow { &mut self.windows_spared } else { &mut self.windows });
        let requests = match f.does {
            _ if !f.requests => None,
            Does::Allow => Some(&mut self.spared),
            Does::StandIn(_) => Some(&mut self.answered),
            Does::Block => Some(&mut self.stopped),
            // What only changes a request stops none.
            _ => None,
        };
        let mut kept = false;
        for shelf in windows.into_iter().chain(requests) {
            shelf.put(f, at, options(line.strip_prefix("@@").unwrap_or(line)).1);
            kept = true;
        }
        if kept {
            self.lines += line;
            self.lines.push('\n');
        }
    }

    /// Whose `url` is, a request that was stopped, when the lists know the address as one they
    /// stop.
    pub fn whose<'u>(&self, url: &'u str) -> Option<Whose<'u>> {
        let host = host(url)?;
        let low = host.to_ascii_lowercase();
        let numbers = numbers(url, &low, None);
        let whole = above(&low).flat_map(|name| [has(&self.everywhere, name), has(&self.elsewhere, name)]).flatten().min();
        let known = |ad: bool| {
            // One that only says which sites or kinds it is about knows no address.
            let about = |f: &Filter<'_>, at: u32| (at >= self.ads) == ad && f.pattern.len() > 3 && !f.scope.page;
            whole == Some(ad) || [&self.stopped, &self.answered].into_iter().any(|shelf| shelf.find(&self.lines, url, &numbers, about).is_some())
        };
        [false, true].into_iter().find(|ad| known(*ad)).map(|ad| Whose { host, ad })
    }

    /// Whether a page at `page` is to be kept from `url`, where the engine's rules do not reach.
    /// `kind` is the engine's name for the kind of request. It says what those rules would: a
    /// filter counts where it says, and an exception wins over all but the important ones.
    pub fn stops<'u>(&self, url: &'u str, page: &str, kind: &str) -> Option<Stop<'u>> {
        let host = host(url)?;
        let (low, on) = (host.to_ascii_lowercase(), self::host(page)?.to_ascii_lowercase());
        let third_party = site_host(&low) != site_host(&on);
        let asked = Asked { host: &low, page, on: &on, third_party, kind: Some(kind) };
        let numbers = numbers(url, &low, Some(&on));
        let find = |shelf: &Shelf, more: fn(&Filter<'_>) -> bool| {
            let found = shelf.find(&self.lines, url, &numbers, |f, _| more(f) && speaks_of(f, &asked));
            found.map(|f| if let Does::StandIn(file) = f.does { Some(file) } else { None })
        };

        let stopped = above(&low).any(|name| has(&self.everywhere, name).is_some() || (third_party && has(&self.elsewhere, name).is_some()))
            || find(&self.stopped, |_| true).is_some()
            || find(&self.answered, |f| !f.if_stopped).is_some();
        let spared = || find(&self.spared, |_| true).is_some();
        let important = || [&self.stopped, &self.answered].into_iter().any(|shelf| find(shelf, |f| f.scope.important).is_some());
        (stopped && (!spared() || important())).then(|| Stop { host, file: find(&self.answered, |_| true).flatten() })
    }

    /// Whether a page at `page` may not open a window at `url`.
    pub fn stops_window(&self, url: &str, page: &str) -> bool {
        let (Some(host), Some(on)) = (host(url), host(page)) else {
            return false;
        };
        let (low, on) = (host.to_ascii_lowercase(), on.to_ascii_lowercase());
        let asked = Asked { host: &low, page, on: &on, third_party: site_host(&low) != site_host(&on), kind: None };
        let numbers = numbers(url, &low, Some(&on));
        let find = |shelf: &Shelf| shelf.find(&self.lines, url, &numbers, |f, _| speaks_of(f, &asked)).is_some();
        find(&self.windows) && !find(&self.windows_spared)
    }
}

/// The host of `url`, without its port.
fn host(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let host = host.rsplit_once(':').filter(|(_, port)| port.bytes().all(|b| b.is_ascii_digit())).map_or(host, |(h, _)| h);
    (!host.is_empty()).then_some(host)
}

/// Whether filter `pattern` is about `url`: `||` starts at a label of the host, `|` at an end of
/// the address, `*` is anything and `^` whatever may come after a name.
fn matches(pattern: &str, url: &str) -> bool {
    let url = url.as_bytes();
    let (pattern, to_end) = pattern.strip_suffix('|').map_or((pattern, false), |p| (p, true));
    if let Some(rest) = pattern.strip_prefix("||") {
        let Some(start) = url.windows(3).position(|w| w == b"://").map(|at| at + 3) else {
            return false;
        };
        let end = url[start..].iter().position(|b| matches!(b, b'/' | b'?' | b'#')).map_or(url.len(), |n| start + n);
        let labels = std::iter::once(start).chain((start..end).filter(|&n| url[n] == b'.').map(|n| n + 1));
        return labels.into_iter().any(|at| here(rest.as_bytes(), &url[at..], to_end));
    }
    if let Some(rest) = pattern.strip_prefix('|') {
        return here(rest.as_bytes(), url, to_end);
    }
    (0..url.len()).any(|at| here(pattern.as_bytes(), &url[at..], to_end))
}

/// Whether `pattern` is about the start of `url` (or all of it, `to_end`).
fn here(pattern: &[u8], url: &[u8], to_end: bool) -> bool {
    let (mut p, mut u) = (0, 0);
    // The last `*`, and where in the address it was last tried.
    let mut star: Option<(usize, usize)> = None;
    loop {
        if p == pattern.len() {
            if !to_end || u == url.len() {
                return true;
            }
        } else if pattern[p] == b'*' {
            star = Some((p, u));
            p += 1;
            continue;
        } else if u < url.len() {
            let after_name = !(url[u].is_ascii_alphanumeric() || matches!(url[u], b'_' | b'-' | b'.' | b'%'));
            if (pattern[p] == b'^' && after_name) || pattern[p].eq_ignore_ascii_case(&url[u]) {
                p += 1;
                u += 1;
                continue;
            }
        } else if pattern[p..] == *b"^" {
            // The end of the address stands for what may come after a name.
            return true;
        }
        match star {
            Some((at, from)) if from < url.len() => {
                star = Some((at, from + 1));
                p = at + 1;
                u = from + 1;
            }
            _ => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "[Adblock Plus 2.0]\n\
        ! Title: a list\n\
        ||ads.example^$third-party\n\
        ||count.example^$third-party\n\
        ||count.example^$third-party\n\
        ||pixel.example^\n\
        ||shop.example/track/*.gif?$image,domain=news.example|~blog.news.example\n\
        /collect?v=$script,xmlhttprequest\n\
        ||cdn.example^$~script,third-party\n\
        /^https?:\\/\\/.*track/$script\n\
        ||styled.example^$replace=/a/b/\n\
        news.example##.banner\n\
        @@||count.example/lib.js$script,domain=shop.example\n\
        @@||bank.example^$document\n\
        ||popup.example^$popup\n\
        ||all.example^$document\n\
        $ping,third-party,domain=pinging.example\n\
        *$font,domain=x.example|films.*\n";

    fn one(text: &str) -> List<'_> {
        List { text, trusted: false, ads: false }
    }

    fn parsed() -> Vec<Value> {
        serde_json::from_str(&rules(&[one(LIST)])).unwrap()
    }

    #[test]
    fn whole_domains_with_one_scope_share_one_rule() {
        let all = parsed();
        let third: Vec<&Value> = all.iter().filter(|r| r["condition"]["requestDomains"] == json!(["ads.example", "count.example"])).collect();
        assert_eq!(third.len(), 1);
        assert_eq!(third[0]["action"]["type"], "block");
        assert_eq!(third[0]["condition"]["domainType"], "thirdParty");
        let ids: BTreeSet<u64> = all.iter().filter_map(|r| r["id"].as_u64()).collect();
        assert!(ids.len() == all.len() && !ids.contains(&0), "every rule has a number of its own");
    }

    #[test]
    fn a_filter_keeps_its_scope() {
        let all = parsed();
        let by = |filter: &str| all.iter().find(|r| r["condition"]["urlFilter"] == filter).cloned().unwrap_or_default();
        let gif = by("||shop.example/track/*.gif?");
        assert_eq!(gif["condition"]["resourceTypes"], json!(["image"]));
        assert_eq!(gif["condition"]["initiatorDomains"], json!(["news.example"]));
        assert_eq!(gif["condition"]["excludedInitiatorDomains"], json!(["blog.news.example"]));
        assert_eq!(by("/collect?v=")["condition"]["resourceTypes"], json!(["script", "xmlhttprequest"]));
        let lib = by("||count.example/lib.js");
        assert_eq!(lib["action"]["type"], "allow");
        assert!(lib["priority"].as_u64() > gif["priority"].as_u64(), "an exception wins");
        let cdn = all.iter().find(|r| r["condition"]["requestDomains"] == json!(["cdn.example"])).unwrap();
        assert_eq!(cdn["condition"]["excludedResourceTypes"], json!(["script", "main_frame"]), "a page itself is never stopped");
        let pings = all.iter().find(|r| r["condition"]["initiatorDomains"] == json!(["pinging.example"])).unwrap();
        assert!(pings["condition"].get("urlFilter").is_none(), "one empty address, and the engine refuses every rule");
        let bank = all.iter().find(|r| r["condition"]["requestDomains"] == json!(["bank.example"])).unwrap();
        assert_eq!(bank["action"]["type"], "allowAllRequests");
    }

    #[test]
    fn what_the_engine_cannot_say_is_left_out_whole() {
        let text = rules(&[one(LIST)]);
        for gone in ["styled.example", "popup.example", "all.example", "banner", "https?"] {
            assert!(!text.contains(gone), "{gone}");
        }
        assert_eq!(filter("||x.example^$domain=~google.*"), None, "an exclusion it cannot name whole");
        assert_eq!(filter("*$script"), None, "nothing is stopped everywhere");
        assert_eq!(rules(&[]), "[]");
    }

    #[test]
    fn sites_let_through_load_everything() {
        let sites = ["shop.example".to_string(), "127.0.0.1:8080".to_string(), "bad*site".to_string()];
        let all: Vec<Value> = serde_json::from_str(&exceptions(&sites)).unwrap();
        let through = |url: &str| all.iter().any(|r| matches(r["condition"]["urlFilter"].as_str().unwrap(), url));
        for url in ["https://shop.example/cart", "http://www.shop.example", "http://127.0.0.1:8080/page"] {
            assert!(through(url), "{url}");
        }
        // The same sites the settings mean, and no others.
        for url in ["https://blog.shop.example/", "https://shop.example.net/", "http://127.0.0.1:9090/", "https://x.example/?https://shop.example/"] {
            assert!(!through(url), "{url}");
        }
        assert!(all.iter().all(|r| r["action"]["type"] == "allowAllRequests" && r["priority"].as_u64() > Some(u64::from(ALLOW))));
        assert_eq!(exceptions(&[]), "[]");
    }

    #[test]
    fn a_stopped_address_is_a_trackers_only_when_the_list_says_so() {
        let known = Trackers::read(&[one(LIST)]);
        for (url, host) in [
            ("https://ads.example/a.js", Some("ads.example")),
            ("https://eu.ads.example:8443/a.js", Some("eu.ads.example")),
            ("https://PIXEL.example/", Some("PIXEL.example")),
            ("https://shop.example/track/one.gif?id=1", Some("shop.example")),
            ("https://shop.example/cart/one.gif?id=1", None),
            ("https://any.example/collect?v=2", Some("any.example")),
            ("https://badads.example/a.js", None),
            ("https://bank.example/", None),
            ("https://news.example/page", None),
            // Stopped on a site where all pings are, it may be anyone's.
            ("https://any.example/a", None),
            ("data:text/plain,ads.example", None),
        ] {
            assert_eq!(known.whose(url).map(|w| w.host), host, "{url}");
        }
    }

    #[test]
    fn without_the_engines_rules_the_list_is_kept_as_they_keep_it() {
        let known = Trackers::read(&[one(LIST)]);
        let page = "https://www.news.example/today";
        for (url, page, kind, host) in [
            // Everything of a kind, on sites named without their end.
            ("https://any.example/a", "https://www.films.com.br/", "font", Some("any.example")),
            ("https://any.example/a", "https://films.net/", "font", Some("any.example")),
            ("https://any.example/a", "https://films.example.net/", "font", None),
            ("https://ads.example/a.js", page, "script", Some("ads.example")),
            ("https://eu.pixel.example/a.gif", page, "image", Some("eu.pixel.example")),
            ("https://EU.Pixel.example/a.gif", page, "image", Some("EU.Pixel.example")),
            ("https://ads.example/a.js", "https://www.ads.example/", "script", None),
            ("https://pixel.example/a.gif", "https://www.pixel.example/", "image", Some("pixel.example")),
            // Let through for one site, and only that script.
            ("https://count.example/lib.js", "https://shop.example/", "script", None),
            ("https://count.example/lib.js", "https://shop.example/", "image", Some("count.example")),
            ("https://count.example/x.js", "https://shop.example/", "script", Some("count.example")),
            ("https://count.example/lib.js", page, "script", Some("count.example")),
            // About some kinds of request, and some sites.
            ("https://cdn.example/a.png", page, "image", Some("cdn.example")),
            ("https://cdn.example/a.js", page, "script", None),
            ("https://shop.example/track/one.gif?id=1", page, "image", Some("shop.example")),
            ("https://shop.example/track/one.gif?id=1", "https://blog.news.example/", "image", None),
            ("https://shop.example/track/one.gif?id=1", "https://other.example/", "image", None),
            ("https://any.example/collect?v=2", page, "xmlhttprequest", Some("any.example")),
            ("https://any.example/collect?v=2", page, "image", None),
            // Everything of a kind, on one site.
            ("https://any.example/a", "https://pinging.example/", "ping", Some("any.example")),
            ("https://any.example/a", page, "ping", None),
            // A page let through whole loads everything.
            ("https://ads.example/a.js", "https://bank.example/login", "script", None),
            ("https://ads.example/a.js", "about:blank", "script", None),
        ] {
            assert_eq!(known.stops(url, page, kind).map(|s| s.host), host, "{kind} {url} on {page}");
        }
    }

    #[test]
    fn an_ad_is_told_from_a_tracker() {
        let trackers = one("||count.example^\n||both.example^$third-party\n/collect?v=\n");
        let ads = List { text: "||ads.example^\n||both.example^\n/collect?\n/banner/*\n||count.example^$script\n", trusted: false, ads: true };
        for lists in [[trackers, ads], [ads, trackers]] {
            let known = Trackers::read(&lists);
            for (url, ad) in [
                ("https://count.example/a.js", Some(false)),
                ("https://ads.example/a.js", Some(true)),
                ("https://both.example/a.js", Some(false)),
                ("https://x.example/collect?v=1", Some(false)),
                ("https://x.example/collect?u=1", Some(true)),
                ("https://x.example/banner/1.png", Some(true)),
                ("https://x.example/1.png", None),
            ] {
                assert_eq!(known.whose(url).map(|w| w.ad), ad, "{url}");
            }
        }
    }

    #[test]
    fn a_window_is_stopped_where_the_lists_say() {
        let known = Trackers::read(&[one("||pop.example^$popup\n||all.example^$all\n@@||pop.example/help$popup\n||ads.example^\n/go/*$popup,domain=films.example\n")]);
        let page = "https://films.example/";
        for (url, stopped) in [
            ("https://pop.example/x", true),
            ("https://pop.example/help", false),
            ("https://all.example/", true),
            ("https://ads.example/", false),
            ("https://x.example/go/1", true),
            ("https://x.example/", false),
        ] {
            assert_eq!(known.stops_window(url, page), stopped, "{url}");
        }
        assert!(!known.stops_window("https://x.example/go/1", "https://other.example/"));
        assert!(known.stops("https://all.example/a.js", page, "script").is_some() && known.stops("https://pop.example/a.js", page, "script").is_none());
    }

    #[test]
    fn a_filter_is_found_by_letters_its_addresses_must_have() {
        assert_eq!(fours("/Ab*cde^fghi|").collect::<Vec<_>>(), [u32::from_le_bytes(*b"fghi")]);
        assert_eq!(fours("abc").count(), 0);
        // Wherever a filter is kept, it is about the same addresses.
        let list = "/pixel-tracker.gif\n-track\ntrack.js\n/a*tracker*/b?\n/stats/v1/*&uid=\n/ad*ad&\n";
        let known = Trackers::read(&[one(list)]);
        for url in [
            "https://x.example/pixel-tracker.gif",
            "https://x.example/PIXEL-Tracker.gif",
            "https://x.example/my-tracking",
            "https://x.example/mytrack.js",
            "https://x.example/abtrackers/b?c",
            "https://x.example/stats/v1/a?b&uid=2",
            "https://x.example/stats/v2/a?b&uid=2",
            "https://x.example/pixel-trackers.gif",
            "https://x.example/ad1/bad&",
            "https://x.example/ad1/ade&",
        ] {
            let tried = list.lines().any(|pattern| matches(pattern, url));
            assert_eq!(known.whose(url).is_some(), tried, "{url}");
        }
    }

    #[test]
    fn patterns_match_as_the_lists_mean_them() {
        for (pattern, url, yes) in [
            ("||a.example^", "https://a.example", true),
            ("||a.example^", "https://b.a.example/x", true),
            ("||a.example^", "https://ba.example/x", false),
            ("||a.example^", "https://x.example/?u=a.example/", false),
            ("|https://a.", "https://a.example/", true),
            ("|https://a.", "http://x/https://a.", false),
            ("/pixel.gif|", "https://a.example/pixel.gif", true),
            ("/pixel.gif|", "https://a.example/pixel.gif?x", false),
            ("/a/*/b^", "https://x.example/a/1/2/b?c", true),
            ("/a/*/b^", "https://x.example/a/1/2/bc", false),
            ("-Track.JS", "https://x.example/my-track.js", true),
            ("ab*abc|", "https://x.example/ababababc", true),
        ] {
            assert_eq!(matches(pattern, url), yes, "{pattern} on {url}");
        }
    }
}
