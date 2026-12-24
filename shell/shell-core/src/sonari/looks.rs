//! What the blocker's lists change in the pages themselves: the empty places ads leave are hidden,
//! and small scripts answer for the ads that some sites wait for. The lists say it in the filter
//! syntax of EasyList and uBlock Origin. Here it becomes a style sheet for every page, and a table
//! where the browser looks up each site a page is of: a page is given only what is about it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde_json::{Value, json};

use super::lists::{List, lines, options, taken_back};

/// Hides whatever a rule is about.
const HIDDEN: &str = "{display:none!important}";

/// What is asked of a selector beyond what style sheets know, by the names the lists give it.
const ASKS: [(&str, &str); 24] = [
    ("has-text", "text"),
    ("contains", "text"),
    ("-abp-contains", "text"),
    ("has", "has"),
    ("-abp-has", "has"),
    ("if", "has"),
    ("not", "not"),
    ("if-not", "not"),
    ("upward", "up"),
    ("nth-ancestor", "up"),
    ("matches-css", "css"),
    ("matches-css-before", "css-before"),
    ("matches-css-after", "css-after"),
    ("matches-attr", "attr"),
    ("matches-path", "path"),
    ("matches-media", "media"),
    ("min-text-length", "long"),
    ("xpath", "xpath"),
    ("others", "others"),
    ("watch-attr", "watch"),
    ("style", "!style"),
    ("remove", "!remove"),
    ("remove-attr", "!remove-attr"),
    ("remove-class", "!remove-class"),
];

/// What a filter does with what it finds.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Look {
    /// Hides what a selector is about.
    Hide(String),
    /// A whole rule of a style sheet.
    Rule(String),
    /// Looks for it step by step, as `look.js` does, told in JSON.
    Steps(String),
    /// Runs a page script: its function, then what it is told, in JSON.
    Run(String),
}

impl Look {
    /// As the table tells it.
    fn told(&self) -> String {
        match self {
            Self::Hide(selector) => format!("{selector}{HIDDEN}"),
            Self::Rule(rule) => rule.clone(),
            Self::Steps(json) => format!("={json}"),
            Self::Run(json) => format!("+{json}"),
        }
    }
}

/// Which sites a filter is about.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Where {
    on: Vec<String>,
    not_on: Vec<String>,
}

/// A name the table can have: a host, or one with any end (`shop.*`).
fn site(name: &str) -> Option<String> {
    let name = name.trim().to_ascii_lowercase();
    let host = name.strip_suffix(".*").unwrap_or(&name);
    let fits = !host.is_empty() && !host.starts_with(['.', '-']) && !host.ends_with('.');
    (fits && host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))).then_some(name)
}

/// The sites before a filter's `##`. None when none of those it is about can be named here.
fn sites(named: &str) -> Option<Where> {
    let mut out = Where::default();
    let mut lost = false;
    for name in named.split(',').map(str::trim).filter(|n| !n.is_empty() && *n != "*") {
        match name.strip_prefix('~') {
            // An exclusion that is lost would make the filter wider.
            Some(name) => out.not_on.push(site(name)?),
            None => match site(name) {
                Some(name) => out.on.push(name),
                None => lost = true,
            },
        }
    }
    (!lost || !out.on.is_empty()).then_some(out)
}

/// A line about pages' looks: its sites, whether it is an exception, and what comes after the mark.
fn split(line: &str) -> Option<(&str, bool, &str)> {
    if line.starts_with(['|', '@', '!']) {
        return None;
    }
    line.match_indices('#').find_map(|(at, _)| {
        let marks = [("#@#", true), ("#@?#", true), ("##", false), ("#?#", false)];
        let (mark, not) = marks.into_iter().find(|(mark, _)| line[at..].starts_with(mark))?;
        Some((&line[..at], not, line[at + mark.len()..].trim()))
    })
}

/// Where the bracket that opens at the start of `text` closes. An argument may be a regular
/// expression or be quoted, with brackets of its own.
fn closes(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let first = bytes.get(1)?;
    let mut at = 1;
    if matches!(first, b'/' | b'"' | b'\'') {
        let end = (2..bytes.len()).find(|&n| {
            let flags = bytes[n + 1..].iter().take_while(|b| b.is_ascii_lowercase()).count();
            bytes[n] == *first && bytes[n - 1] != b'\\' && bytes.get(n + 1 + flags) == Some(&b')')
        });
        if let Some(end) = end {
            at = end + 1;
        }
    }
    let (mut depth, mut quote) = (0, None);
    while at < bytes.len() {
        match (bytes[at], quote) {
            (b'\\', _) => at += 1,
            (b, Some(q)) if b == q => quote = None,
            (_, Some(_)) => {}
            (b @ (b'"' | b'\''), None) => quote = Some(b),
            (b'(', None) => depth += 1,
            (b')', None) if depth == 0 => return Some(at),
            (b')', None) => depth -= 1,
            _ => {}
        }
        at += 1;
    }
    None
}

/// The next thing asked in `text` that style sheets do not know: where it begins, its name in
/// [`ASKS`], its argument, and where it ends.
fn asked(text: &str) -> Option<(usize, &'static str, &str, usize)> {
    let bytes = text.as_bytes();
    let (mut at, mut quote) = (0, None);
    while at < bytes.len() {
        match (bytes[at], quote) {
            (b'\\', _) => at += 1,
            (b, Some(q)) if b == q => quote = None,
            (_, Some(_)) => {}
            (b @ (b'"' | b'\''), None) => quote = Some(b),
            (b':', None) => {
                let rest = &text[at + 1..];
                let name = rest.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).next().unwrap_or_default();
                if rest[name.len()..].starts_with('(')
                    && let Some((theirs, ours)) = ASKS.iter().find(|(theirs, _)| *theirs == name)
                {
                    let open = at + 1 + name.len();
                    let close = open + closes(&text[open..])?;
                    let said = &text[open + 1..close];
                    // Style sheets know these two, unless what is in them is not theirs to know.
                    if !matches!(*theirs, "has" | "not") || asked(said).is_some() {
                        return Some((at, ours, said, close + 1));
                    }
                    at = close;
                }
            }
            _ => {}
        }
        at += 1;
    }
    None
}

/// Whether `text` can stand in a style sheet without ending the rule it is in.
fn tame(text: &str) -> bool {
    !text.contains(['{', '}', '<', '\n']) && !text.contains("/*")
}

/// A selector that style sheets do not know, as steps in JSON: `s` selects, `t` are the steps, `a`
/// is what is done.
fn steps(selector: &str) -> Option<Value> {
    let (mut start, mut tasks, mut act) = (None, Vec::new(), None);
    let mut rest = selector.trim();
    while let Some((at, name, said, end)) = asked(rest) {
        let before = rest[..at].trim_end();
        if start.is_none() {
            start = Some(before.trim_start().to_string());
        } else if !before.is_empty() {
            tasks.push(json!(["more", rest[..at].trim_end()]));
        }
        let said = said.trim();
        match name {
            _ if act.is_some() => return None,
            "!style" if tame(said) && !said.contains("url(") && !said.contains('\\') => act = Some(json!(["style", said])),
            "!style" => return None,
            _ if name.starts_with('!') => act = Some(json!([&name[1..], said])),
            "has" | "not" => tasks.push(json!([name, steps(said)?])),
            _ => tasks.push(json!([name, said])),
        }
        rest = &rest[end..];
    }
    let left = rest.trim_end();
    match (&start, left.is_empty()) {
        (None, _) => start = Some(left.to_string()),
        (Some(_), false) if act.is_none() => tasks.push(json!(["more", left])),
        (Some(_), false) => return None,
        _ => {}
    }
    let mut out = serde_json::Map::new();
    out.insert("s".into(), start.unwrap_or_default().into());
    if !tasks.is_empty() {
        out.insert("t".into(), tasks.into());
    }
    if let Some(act) = act {
        out.insert("a".into(), act);
    }
    Some(out.into())
}

/// `selectors`, cut at the commas between them.
fn apart(selectors: &str) -> Vec<&str> {
    let bytes = selectors.as_bytes();
    let (mut out, mut from, mut at, mut quote) = (Vec::new(), 0, 0, None);
    while at < bytes.len() {
        match (bytes[at], quote) {
            (b'\\', _) => at += 1,
            (b, Some(q)) if b == q => quote = None,
            (_, Some(_)) => {}
            (b @ (b'"' | b'\''), None) => quote = Some(b),
            (b'(', None) => at += closes(&selectors[at..]).unwrap_or(0),
            (b',', None) => {
                out.push(selectors[from..at].trim());
                from = at + 1;
            }
            _ => {}
        }
        at += 1;
    }
    out.push(selectors[from..].trim());
    out
}

/// What the text after a filter's mark does; nothing when it asks for what is not known here.
fn looks(body: &str) -> Vec<Look> {
    if body.is_empty() || body.starts_with(['^', '+']) {
        return Vec::new();
    }
    if asked(body).is_none() {
        return if tame(body) { vec![Look::Hide(body.to_string())] } else { Vec::new() };
    }
    let look = |one: &str| {
        let Some((at, name, said, end)) = asked(one) else {
            return tame(one).then(|| Look::Hide(one.to_string()));
        };
        let steps = steps(one)?;
        // A rule of its own is all it takes.
        if name == "!style" && end == one.len() && tame(&one[..at]) && at > 0 {
            return Some(Look::Rule(format!("{}{{{}}}", &one[..at], said.trim())));
        }
        (!(steps["s"] == "" && steps.get("t").is_none())).then(|| Look::Steps(steps.to_string()))
    };
    apart(body).into_iter().filter_map(look).collect()
}

/// Whether many can share one rule: a selector the engine does not know spoils the whole rule.
fn plain(selector: &str) -> bool {
    selector.strip_prefix(['.', '#']).is_some_and(|name| {
        name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    })
}

/// The page scripts, from `scripts.js`, which `make-scripts.mjs` writes: a function after each line
/// that begins with `//@`, which names it and the functions it needs, then a line that begins with
/// `//=` for each script a filter may ask for, with its function, who may ask, and its names.
#[derive(Clone, Debug, Default)]
pub struct Scripts<'a> {
    functions: HashMap<&'a str, (Vec<&'a str>, &'a str)>,
    /// The function a name stands for, and whether only the lists of its authors may ask for it.
    named: HashMap<&'a str, (&'a str, bool)>,
}

impl<'a> Scripts<'a> {
    pub fn read(text: &'a str) -> Self {
        let mut out = Self::default();
        let (functions, named) = text.split_once("\n//= ").unwrap_or((text, ""));
        for part in functions.split("\n//@ ").skip(1) {
            let (names, body) = part.split_once('\n').unwrap_or((part, ""));
            let mut names = names.split_whitespace();
            if let Some(name) = names.next() {
                out.functions.insert(name, (names.collect(), body));
            }
        }
        for line in named.lines() {
            let mut words = line.trim_start_matches("//= ").split_whitespace();
            if let (Some(function), Some(who)) = (words.next(), words.next()) {
                out.named.extend(words.map(|name| (name, (function, who == "trusted"))));
            }
        }
        out
    }

    /// What `+js(…)` asks for.
    fn call(&self, said: &str, trusted: bool) -> Option<Look> {
        let mut words = arguments(said);
        let name = words.first()?.strip_suffix(".js").unwrap_or(&words[0]).to_string();
        let (function, _) = self.named.get(name.as_str()).filter(|(_, theirs)| trusted || !theirs)?;
        words[0] = (*function).to_string();
        Some(Look::Run(Value::from(words).to_string()))
    }

    /// Adds `name` to `all` after what it needs.
    fn with_needs(&self, name: &'a str, all: &mut Vec<&'a str>) {
        if !all.contains(&name) {
            all.push(name);
            for need in self.functions.get(name).map(|(needs, _)| needs.as_slice()).unwrap_or_default() {
                self.with_needs(need, all);
            }
        }
    }
}

/// The words between the brackets of `+js(…)`: at commas, unless one is quoted or comes after `\`.
fn arguments(said: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = said.trim();
    loop {
        let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\'' | '`'));
        let quoted = quote.and_then(|q| {
            let end = rest[1..].match_indices(q).map(|(at, _)| at + 1).find(|&at| !rest[..at].ends_with('\\'))?;
            let after = rest[end + 1..].trim_start();
            (after.is_empty() || after.starts_with(',')).then(|| (rest[1..end].replace(&format!("\\{q}"), &q.to_string()), after))
        });
        let (word, after) = quoted.unwrap_or_else(|| {
            let end = rest.match_indices(',').map(|(at, _)| at).find(|&at| !rest[..at].ends_with('\\')).unwrap_or(rest.len());
            (rest[..end].trim().replace("\\,", ","), &rest[end..])
        });
        out.push(word);
        match after.strip_prefix(',') {
            Some(more) => rest = more.trim_start(),
            None => return out,
        }
    }
}

/// What the lists change in pages.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Looks {
    /// The style sheet for every page, but those of the `quiet` sites.
    pub sheet: String,
    pub quiet: Vec<String>,
    /// Another one, for every page but theirs and those of the `picky` sites: they do without some
    /// of it, and have the rest from the table. Sites are named as in a filter (`a.example`, `a.*`).
    pub most: String,
    pub picky: Vec<String>,
    /// The table: which site has what ([`has`] finds it), and what that is.
    pub sites: String,
    pub told: String,
}

/// Things told once each, and which of them each site has.
#[derive(Debug, Default)]
struct Table {
    /// Where each begins in `told`, and its length.
    places: HashMap<String, (usize, usize)>,
    told: String,
    of: BTreeMap<String, BTreeSet<(usize, usize)>>,
}

impl Table {
    fn add(&mut self, site: &str, look: &Look) {
        let place = *self.places.entry(look.told()).or_insert_with_key(|told| {
            let from = self.told.len();
            self.told.push_str(told);
            (from, told.len())
        });
        self.of.entry(site.to_string()).or_default().insert(place);
    }

    /// Lets `site` be without one, when any site has it.
    fn spare(&mut self, site: &str, look: &Look) {
        if let Some(place) = self.places.get(&look.told()) {
            self.of.entry(format!("~{site}")).or_default().insert(*place);
        }
    }

    /// The sites in order, a line for each: its name, then where its things are.
    fn sites(&self) -> String {
        let mut out = String::from("\n");
        for (site, places) in &self.of {
            let places: Vec<String> = places.iter().map(|(from, long)| format!("{from}+{long}")).collect();
            out += &format!("{site}\t{}\n", places.join(","));
        }
        out
    }
}

/// The sites where the sheet for every page is not used (`@@||site^$generichide`).
fn quiet(line: &str, sites: &mut BTreeSet<String>) {
    let Some(rest) = line.strip_prefix("@@") else {
        return;
    };
    let (pattern, options) = options(rest);
    let mut all = options.split(',');
    if !all.clone().any(|o| matches!(o, "generichide" | "ghide" | "elemhide" | "ehide")) {
        return;
    }
    if let Some(named) = all.find_map(|o| o.strip_prefix("domain=").or_else(|| o.strip_prefix("from="))) {
        sites.extend(named.split('|').filter_map(site));
    } else if let Some(host) = pattern.trim_start_matches(['|', '*']).split("://").last().and_then(|rest| rest.split(['/', '^']).next()) {
        // Without the path it was about: less is hidden, never more.
        sites.extend(site(host));
    }
}

/// What `lists` change in pages, with the page scripts `scripts` tells of.
pub fn read(lists: &[List<'_>], scripts: &Scripts<'_>) -> Looks {
    let back = taken_back(lists);
    let mut everywhere: BTreeMap<Look, BTreeSet<String>> = BTreeMap::new();
    let mut some: Vec<(Where, Look)> = Vec::new();
    // What exceptions take back: from a site, or (with none) from every one.
    let mut spared: Vec<(Option<String>, Look)> = Vec::new();
    // The sites no script runs on.
    let mut still = Vec::new();
    let mut quiet_sites = BTreeSet::new();

    for (list, line) in lists.iter().flat_map(|list| lines(list.text).map(move |line| (list, line))) {
        quiet(line, &mut quiet_sites);
        let Some((named, exception, body)) = split(line).filter(|_| !back.contains(line)) else {
            continue;
        };
        let Some(sites) = sites(named) else {
            continue;
        };
        let found = if let Some(said) = body.strip_prefix("+js(").and_then(|rest| rest.strip_suffix(')')) {
            if exception && said.trim().is_empty() {
                still.extend(sites.on);
                continue;
            }
            // An exception takes back what any list asked for. No script runs on every site.
            let call = scripts.call(said, list.trusted || exception);
            call.into_iter().filter(|_| exception || !sites.on.is_empty()).collect()
        } else {
            looks(body)
        };
        for look in found {
            if !exception && sites.on.is_empty() {
                everywhere.entry(look).or_default().extend(sites.not_on.iter().cloned());
            } else if !exception {
                some.push((sites.clone(), look));
            } else if sites.on.is_empty() {
                spared.push((None, look));
            } else {
                spared.extend(sites.on.iter().map(|site| (Some(site.clone()), look.clone())));
            }
        }
    }

    let nowhere: HashSet<&Look> = spared.iter().filter(|(site, _)| site.is_none()).map(|(_, look)| look).collect();
    everywhere.retain(|look, _| !nowhere.contains(look) && !matches!(look, Look::Hide(selector) if slow(selector)));
    some.retain(|(_, look)| !nowhere.contains(look));
    for (site, look) in &spared {
        if let (Some(site), Some(not_on)) = (site, everywhere.get_mut(look)) {
            not_on.insert(site.clone());
        }
    }

    let mut out = Looks { quiet: quiet_sites.into_iter().collect(), ..Looks::default() };
    // The sheet has what is hidden on every site; what some are spared from is looked up.
    let mut table = Table::default();
    out.sheet = sheet(everywhere.iter().filter(|(_, not_on)| not_on.is_empty()).map(|(look, _)| look));
    out.most = sheet(everywhere.iter().filter(|(_, not_on)| !not_on.is_empty()).map(|(look, _)| look));
    let mut picky = BTreeSet::new();
    for (look, not_on) in &everywhere {
        if matches!(look, Look::Steps(_)) {
            table.add(EVERY, look);
        } else if !not_on.is_empty() {
            table.add(MOST, look);
            picky.extend(not_on.iter().cloned());
        }
    }
    out.picky = picky.into_iter().collect();
    for (sites, look) in &some {
        for site in &sites.on {
            table.add(site, look);
        }
    }
    let not_on = some.iter().flat_map(|(sites, look)| sites.not_on.iter().map(move |site| (site, look)));
    let not_everywhere = everywhere.iter().flat_map(|(look, sites)| sites.iter().map(move |site| (site, look)));
    let exceptions = spared.iter().filter_map(|(site, look)| Some((site.as_ref()?, look)));
    for (site, look) in not_on.chain(not_everywhere).chain(exceptions) {
        table.spare(site, look);
    }
    if !still.is_empty() {
        let scripts: Vec<(usize, usize)> = table.places.iter().filter(|(told, _)| told.starts_with('+')).map(|(_, place)| *place).collect();
        for site in still {
            table.of.entry(format!("~{site}")).or_default().extend(&scripts);
        }
    }
    for site in &out.quiet {
        table.of.entry(format!("!{site}")).or_default();
    }
    out.sites = table.sites();
    out.told = table.told;
    out
}

/// Whether `selector` is one that would slow every page down: it is about whatever stands after
/// something, with no id or class to know that by. The engine looks for those at each element, and
/// at each change of the page. Of 14,000 in the lists 15 are so, and they took more time than all
/// the others together.
fn slow(selector: &str) -> bool {
    let (mut depth, mut quoted, mut escaped) = (0usize, false, false);
    // Of the part after the last combinator; and whether any combinator is of that kind.
    let (mut named, mut after) = (false, false);
    for c in selector.chars() {
        match c {
            _ if std::mem::take(&mut escaped) => {}
            '\\' => escaped = true,
            '"' => quoted = !quoted,
            _ if quoted => {}
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            _ if depth > 0 => {}
            '~' | '+' => (after, named) = (true, false),
            ' ' | '>' => named = false,
            '.' | '#' => named = true,
            _ => {}
        }
    }
    after && !named
}

/// `looks` as a style sheet: those a sheet can say.
fn sheet<'a>(looks: impl Iterator<Item = &'a Look>) -> String {
    let (mut together, mut alone) = (Vec::new(), String::new());
    for look in looks {
        match look {
            Look::Hide(selector) if plain(selector) => together.push(selector.as_str()),
            Look::Hide(_) | Look::Rule(_) => alone += &format!("{}\n", look.told()),
            _ => {}
        }
    }
    let together: String = together.chunks(500).map(|some| format!("{}{HIDDEN}\n", some.join(","))).collect();
    together + &alone
}

/// The name of what every site has, and that of [`Looks::most`].
const EVERY: &str = "*";
const MOST: &str = "+";

/// The names the table may know `host` by: its own, those it is under, and each with any end.
fn names(host: &str) -> Vec<String> {
    let under = |name: &str| std::iter::successors(Some(name.to_string()), |name| name.split_once('.').map(|(_, up)| up.to_string())).collect::<Vec<_>>();
    let mut out = under(host);
    let labels: Vec<&str> = host.split('.').collect();
    // Many countries sell names under a second one of theirs: `shop.com.br`.
    let second = |name: &str| matches!(name, "co" | "com" | "org" | "net" | "gov" | "edu" | "ac" | "go" | "ne" | "or");
    let ends = match labels.as_slice() {
        [.., name, country] if labels.len() > 2 && country.len() == 2 && second(name) => 2,
        _ => 1,
    };
    if labels.len() > ends {
        out.extend(under(&labels[..labels.len() - ends].join(".")).into_iter().map(|name| format!("{name}.*")));
    }
    out
}

/// What a page has.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Has {
    /// Where in the table's second part its things are: from where, and how long.
    pub places: Vec<(usize, usize)>,
    /// Whether [`Looks::sheet`] and [`Looks::most`] are for it.
    pub sheet: bool,
    pub most: bool,
}

/// What a page of `host` has. `sites` is the table's first part.
pub fn has(sites: &str, host: &str) -> Has {
    let line = |name: &str| -> Option<Vec<(usize, usize)>> {
        let (mut low, mut high) = (0, sites.len().saturating_sub(1));
        // Both are at the end of a line, and the one looked for is between them.
        while low < high {
            let middle = low + (high - low) / 2;
            let start = sites[..=middle].rfind('\n').unwrap_or(low);
            let end = sites[start + 1..].find('\n').map_or(high, |at| start + 1 + at);
            let (there, found) = sites[start + 1..end].split_once('\t').unwrap_or_default();
            match there.cmp(name) {
                std::cmp::Ordering::Less => low = end,
                std::cmp::Ordering::Greater => high = start,
                std::cmp::Ordering::Equal => {
                    let place = |one: &str| one.split_once('+').and_then(|(from, long)| Some((from.parse().ok()?, long.parse().ok()?)));
                    return Some(found.split(',').filter_map(place).collect());
                }
            }
        }
        None
    };
    let names = names(host);
    let all = |sign: &str| -> BTreeSet<(usize, usize)> { names.iter().filter_map(|name| line(&format!("{sign}{name}"))).flatten().collect() };
    let (mut own, spared) = (all(""), all("~"));
    let sheet = !names.iter().any(|name| line(&format!("!{name}")).is_some());
    let mut most = sheet;
    if sheet {
        own.extend(line(EVERY).unwrap_or_default());
        let whole = line(MOST).unwrap_or_default();
        if whole.iter().any(|place| spared.contains(place)) {
            (most, own) = (false, own.into_iter().chain(whole).collect());
        }
    }
    Has { places: own.difference(&spared).copied().collect(), sheet, most }
}

/// What a page of `host` is given: JavaScript that hides and runs what `told` says, with those of
/// `scripts` it needs and `look`, which is `look.js`. Nothing when there is nothing to do.
pub fn script(host: &str, told: &[String], scripts: &Scripts<'_>, look: &str) -> Option<String> {
    let (mut rules, mut steps, mut calls, mut functions) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for one in told {
        if let Some(json) = one.strip_prefix('=') {
            steps.push(json);
        } else if let Some(json) = one.strip_prefix('+') {
            let said: Vec<String> = serde_json::from_str(json).ok()?;
            // One that is not there (the list is newer than the scripts) is left out.
            let Some((name, _)) = said.first().and_then(|name| scripts.functions.get_key_value(name.as_str())) else {
                continue;
            };
            scripts.with_needs(name, &mut functions);
            let words: Vec<String> = said[1..].iter().map(|word| format!(", {}", Value::from(word.as_str()))).collect();
            calls.push(format!("[{name}{}]", words.concat()));
        } else {
            rules.push(one.as_str());
        }
    }
    if rules.is_empty() && steps.is_empty() && calls.is_empty() {
        return None;
    }
    // A page without an address of its own (a frame written by the one around it) has that one's.
    let mut out = format!("(() => {{\nif ((location.hostname || self.origin.split(/[/:]+/)[1]) !== {}) {{ return; }}\n", Value::from(host));
    if !calls.is_empty() {
        out += "const scriptletGlobals = {};\n";
        for name in functions {
            out += scripts.functions[name].1;
            out.push('\n');
        }
        out += &format!("for (const [run, ...said] of [{}]) {{\n    try {{ run(...said); }} catch {{ }}\n}}\n", calls.join(", "));
    }
    if !(rules.is_empty() && steps.is_empty()) {
        out += &format!("{look}\nhide({}, [{}]);\n", Value::from(rules.join("\n")), steps.join(", "));
    }
    out += "})();\n";
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCRIPTS: &str = "/* a licence */\n//@ setConstant safe\nfunction setConstant() { safe(); }\n//@ safe\nfunction safe() {}\n//@ setCookie safe\n\
        function setCookie() {}\n//@ trustedSet\nfunction trustedSet() {}\n//= setConstant any set-constant set\n//= setCookie any set-cookie\n\
        //= trustedSet trusted trusted-set\n";

    fn of(text: &str) -> Looks {
        read(&[List { text, trusted: true, ads: true }], &Scripts::read(SCRIPTS))
    }

    /// What a page of `host` has.
    fn on(looks: &Looks, host: &str) -> Vec<String> {
        has(&looks.sites, host).places.into_iter().map(|(from, long)| looks.told[from..from + long].to_string()).collect()
    }

    #[test]
    fn what_every_page_hides_is_one_sheet() {
        let looks = of("##.ad\n###banner\n##a[href^=\"https://ads.\"]\n##div:has(> .ad)\n##.spared\nshop.example#@#.spared\n#@#.wrong\n##.wrong\n~news.example##.most\n");
        assert_eq!(looks.sheet, "#banner,.ad{display:none!important}\na[href^=\"https://ads.\"]{display:none!important}\ndiv:has(> .ad){display:none!important}\n");
        assert_eq!(looks.most, ".most,.spared{display:none!important}\n");
        assert_eq!(looks.picky, ["news.example", "shop.example"]);
        assert_eq!(has(&looks.sites, "any.example"), Has { places: Vec::new(), sheet: true, most: true });
        assert!(!has(&looks.sites, "news.example").most);
        assert_eq!(on(&looks, "www.shop.example"), [".most{display:none!important}"]);
        assert_eq!(on(&looks, "news.example"), [".spared{display:none!important}"]);
    }

    #[test]
    fn what_would_slow_every_page_is_left_out_there() {
        for selector in ["#a ~ *", "#wrapper ~ a[href][style=\"top: 0;left: 0\"]", "#top + div[id][class]", ".x ~ div.y > img[a=\"~\"]"] {
            assert!(slow(selector), "{selector}");
        }
        for selector in ["#a ~ .b", ".a+.b[x]", "a[href~=\"x y\"]", "div[title=\"a ~ b\"]", "p:has(+ div)", ".a\\+b", "div > p"] {
            assert!(!slow(selector), "{selector}");
        }
        let looks = of("###a ~ *\n##.b\nshop.example###a ~ *\n");
        assert_eq!(looks.sheet, ".b{display:none!important}\n");
        assert_eq!(on(&looks, "shop.example"), ["#a ~ *{display:none!important}"], "one site may have it");
    }

    #[test]
    fn a_site_has_what_is_about_it() {
        let looks = of("a.example,b.*,~c.a.example##.box\na.example##.x:style(height: 0 !important;)\na.example,/^b/##.y\n/^only/##.z\na.example/path##.p\n\
            a.example##.bad{color:red}\na.example##^script:has-text(ad)\na.example#$#abort x\n");
        let all = [".box{display:none!important}", ".x{height: 0 !important;}", ".y{display:none!important}"];
        assert_eq!(on(&looks, "a.example"), all);
        assert_eq!(on(&looks, "www.a.example"), all);
        assert_eq!(on(&looks, "c.a.example"), all[1..]);
        assert_eq!(on(&looks, "www.b.com.br"), all[..1]);
        assert_eq!(on(&looks, "ba.example"), [""; 0]);
        assert!(!looks.told.contains(".z") && !looks.told.contains(".p{") && !looks.told.contains("script"));
        assert!(looks.sheet.is_empty());
    }

    #[test]
    fn a_host_is_known_by_the_names_above_it() {
        assert_eq!(names("www.shop.com.br"), ["www.shop.com.br", "shop.com.br", "com.br", "br", "www.shop.*", "shop.*"]);
        assert_eq!(names("a.example"), ["a.example", "example", "a.*"]);
        assert_eq!(names("co.uk"), ["co.uk", "uk", "co.*"]);
        assert_eq!(names("localhost"), ["localhost"]);
    }

    #[test]
    fn every_line_of_the_table_is_found() {
        let text: String = (0..700).map(|n| format!("h{}.example##.n{n}\n", n * 37 % 701)).collect();
        let looks = of(&text);
        for n in 0..700 {
            assert_eq!(on(&looks, &format!("h{}.example", n * 37 % 701)), [format!(".n{n}{HIDDEN}")]);
        }
        assert!(on(&looks, "h700.example.net").is_empty() && on(&looks, "zz").is_empty() && on(&looks, "0").is_empty());
        assert!(has("", "a.example").places.is_empty() && has("\n", "a.example").places.is_empty());
    }

    #[test]
    fn what_a_sheet_cannot_say_is_told_in_steps() {
        let steps = |body: &str| looks(body).iter().map(Look::told).collect::<Vec<_>>();
        for (body, told) in [
            ("div:has-text(Ad)", r#"={"s":"div","t":[["text","Ad"]]}"#),
            ("div:has-text(/^Ad(s|vert)?\\)$/i):upward(2)", r#"={"s":"div","t":[["text","/^Ad(s|vert)?\\)$/i"],["up","2"]]}"#),
            ("li:has(> a:has-text(Ad)) > b", r#"={"s":"li","t":[["has",{"s":"> a","t":[["text","Ad"]]}],["more"," > b"]]}"#),
            ("p:not(:has-text(\"a)b\"))", r#"={"s":"p","t":[["not",{"s":"","t":[["text","\"a)b\""]]}]]}"#),
            (".x:remove()", r#"={"a":["remove",""],"s":".x"}"#),
            (".x:has-text(a):style(color: red)", r#"={"a":["style","color: red"],"s":".x","t":[["text","a"]]}"#),
            (":xpath(//div[@id=\"a\"])", r#"={"s":"","t":[["xpath","//div[@id=\"a\"]"]]}"#),
            ("a[title=\":has-text(x)\"]", "a[title=\":has-text(x)\"]{display:none!important}"),
            ("div:not(.a):has(b)", "div:not(.a):has(b){display:none!important}"),
        ] {
            assert_eq!(steps(body), [told], "{body}");
        }
        assert_eq!(steps("a:has-text(x, y), b").len(), 2, "each on its own");
        for body in [".x:style(background: url(//a))", ".x:style(a}b{c)", ".x:remove() > b", "", "^script"] {
            assert_eq!(steps(body), Vec::<String>::new(), "{body}");
        }
    }

    #[test]
    fn scripts_run_where_they_are_asked_for() {
        let looks = of("a.example,b.*##+js(set, ads.on, false)\na.example##+js(set-cookie, seen, '1, 2')\na.example##+js(unknown, x)\n##+js(set, all, 1)\n\
            c.a.example#@#+js(set-constant.js, ads.on, false)\nd.a.example#@#+js()\ne.example##+js(set, a\\,b, 1)\nd.a.example##.x\n");
        let set = r#"+["setConstant","ads.on","false"]"#;
        assert_eq!(on(&looks, "a.example"), [set, r#"+["setCookie","seen","1, 2"]"#]);
        assert_eq!(on(&looks, "b.net"), [set]);
        assert_eq!(on(&looks, "c.a.example"), [r#"+["setCookie","seen","1, 2"]"#]);
        assert_eq!(on(&looks, "d.a.example"), [".x{display:none!important}"]);
        assert_eq!(on(&looks, "e.example"), [r#"+["setConstant","a,b","1"]"#]);
        assert!(!looks.told.contains("unknown") && !looks.told.contains("all"));
    }

    #[test]
    fn only_the_scripts_authors_may_ask_for_some() {
        let text = "a.example##+js(trusted-set, x, 1)\n";
        let scripts = Scripts::read(SCRIPTS);
        let asked = |trusted: bool| read(&[List { text, trusted, ads: true }], &scripts).told.contains("trustedSet");
        assert!(asked(true) && !asked(false));
    }

    #[test]
    fn some_sites_do_without_the_sheet() {
        let looks = of("@@||a.example^$generichide\n@@||b.*^$ghide\n@@*$ghide,domain=c.example|d.example\n@@||e.example/path/$elemhide\n@@||f.example^$script\n");
        assert_eq!(looks.quiet, ["a.example", "b.*", "c.example", "d.example", "e.example"]);
        let looks = of("@@||a.example^$generichide\n@@||b.*^$ghide\n##.x\na.example,b.*,f.example#@#.x\n##.y\nz.example#@#.y\nz.example,a.example##.z\n##p:has-text(a)\n");
        let own = ".z{display:none!important}";
        assert_eq!(on(&looks, "www.a.example"), [own], "only what is said of it");
        assert!(!has(&looks.sites, "a.example").sheet && !has(&looks.sites, "a.example").most && has(&looks.sites, "f.example").sheet);
        assert!(on(&looks, "b.com.br").is_empty());
        assert_eq!(on(&looks, "f.example"), [".y{display:none!important}", r#"={"s":"p","t":[["text","a"]]}"#]);
    }

    #[test]
    fn a_page_is_given_only_what_it_needs() {
        let scripts = Scripts::read(SCRIPTS);
        let given = |told: &[&str]| script("a.example", &told.iter().map(ToString::to_string).collect::<Vec<_>>(), &scripts, "LOOK");
        let set = given(&[r#"+["setConstant","x\"","1"]"#, r#"+["gone"]"#]).unwrap();
        assert!(set.contains("!== \"a.example\"") && set.contains("[[setConstant, \"x\\\"\", \"1\"]]"), "{set}");
        assert!(set.contains("function setConstant") && set.contains("function safe") && !set.contains("setCookie") && !set.contains("LOOK"));
        let hidden = given(&[".x{a:b}", ".y{c:d}", r#"={"s":"p"}"#]).unwrap();
        assert!(hidden.contains("LOOK\nhide(\".x{a:b}\\n.y{c:d}\", [{\"s\":\"p\"}]);") && !hidden.contains("function"));
        assert!(given(&[]).is_none() && given(&[r#"+["gone"]"#]).is_none());
    }
}
