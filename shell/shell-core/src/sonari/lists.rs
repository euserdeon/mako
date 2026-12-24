//! The lists a blocker is made of, as their authors write them: what of a list is meant for a
//! browser like this one, and the words a filter is cut into. What the filters do is in
//! [`super::trackers`] (requests) and [`super::looks`] (what a page shows and runs).

use std::collections::HashSet;

/// One list, whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct List<'a> {
    pub text: &'a str,
    /// Its authors are those of the page scripts too: it may ask for the ones that write into a
    /// page what the filter says.
    pub trusted: bool,
    /// What it stops are ads, and not trackers.
    pub ads: bool,
}

/// What the lists ask about the browser that reads them, and holds here. Whatever else they ask
/// about (other browsers, phones, abilities the engine lacks) does not.
const HOLDS: [&str; 5] = ["env_chromium", "env_mv3", "ext_ubol", "ext_ublock", "true"];

/// Whether `condition` holds: names, `!`, and `&&` before `||`.
fn holds(condition: &str) -> bool {
    condition.split("||").any(|all| {
        all.split("&&").all(|name| {
            let name = name.trim();
            let (not, name) = name.strip_prefix('!').map_or((false, name), |rest| (true, rest.trim()));
            HOLDS.contains(&name) != not
        })
    })
}

/// The filters of `text` that are meant for this browser, without comments.
pub fn lines(text: &str) -> impl Iterator<Item = &str> {
    // For each `!#if` that is open: whether its part is read, and whether the one around it is.
    let mut open: Vec<(bool, bool)> = Vec::new();
    text.lines().filter_map(move |line| {
        let line = line.trim();
        let read = open.last().is_none_or(|(read, _)| *read);
        if let Some(said) = line.strip_prefix("!#") {
            if let Some(condition) = said.strip_prefix("if ") {
                open.push((read && holds(condition), read));
            } else if said.trim_end() == "else" {
                if let Some((read, around)) = open.last_mut() {
                    *read = *around && !*read;
                }
            } else if said.trim_end() == "endif" {
                open.pop();
            }
            return None;
        }
        (read && !line.is_empty() && !line.starts_with(['!', '['])).then_some(line)
    })
}

/// The filters the lists take back themselves (`badfilter`), as they were written.
pub fn taken_back<'a>(lists: &[List<'a>]) -> HashSet<String> {
    let back = |line: &'a str| {
        let (pattern, options) = options(line);
        let mut left = options.split(',').filter(|o| *o != "badfilter").peekable();
        let rest = left.peek().is_some().then(|| left.collect::<Vec<_>>().join(","));
        match rest {
            Some(options) if !options.is_empty() => format!("{pattern}${options}"),
            _ => pattern.to_string(),
        }
    };
    lists.iter().flat_map(|list| lines(list.text)).filter(|line| line.contains("badfilter")).map(back).collect()
}

/// Every option a filter about requests may have, with what it takes after `=` left out.
const OPTIONS: [&str; 62] = [
    "1p", "3p", "all", "badfilter", "beacon", "cname", "csp", "css", "denyallow", "doc", "document", "domain", "ehide",
    "elemhide", "first-party", "font", "frame", "from", "genericblock", "generichide", "ghide", "header", "image",
    "important", "inline-font", "inline-script", "ipaddress", "match-case", "media", "method", "object",
    "object-subrequest", "other", "permissions", "ping", "popunder", "popup", "reason", "redirect", "redirect-rule",
    "removeparam", "replace", "requestheader", "responseheader", "rewrite", "script", "shide", "specifichide",
    "strict1p", "strict3p", "stylesheet", "subdocument", "third-party", "to", "top", "uritransform", "urlskip", "webrtc",
    "websocket", "xhr", "xmlhttprequest", "_",
];

/// A filter about requests, cut where its options begin: at the first `$` that one comes after. An
/// address may have a `$` of its own.
pub fn options(line: &str) -> (&str, &str) {
    let starts = |rest: &str| {
        let name = rest.strip_prefix('~').unwrap_or(rest);
        let name = name.split([',', '=']).next().unwrap_or_default();
        OPTIONS.contains(&name) || (!name.is_empty() && name.bytes().all(|b| b == b'_'))
    };
    line.match_indices('$').find(|(at, _)| starts(&line[at + 1..])).map_or((line, ""), |(at, _)| (&line[..at], &line[at + 1..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_is_read_for_this_browser() {
        let text = "[Adblock Plus 2.0]\n! Title: a list\n||one.example^\n\n!#if env_firefox\n||fox.example^\n!#else\n||two.example^\n!#endif\n\
            !#if env_safari || ext_ubol\n||three.example^\n!#if cap_html_filtering\n||deep.example^\n!#else\n||four.example^\n!#endif\n!#endif\n\
            !#if env_mobile\n!#if env_chromium\n||phone.example^\n!#else\n||fridge.example^\n!#endif\n!#endif\n!#if !env_mobile && env_chromium\n||five.example^\n!#endif\n\
            !#safari_cb_affinity(general)\n###banner\n";
        let read: Vec<&str> = lines(text).collect();
        assert_eq!(
            read,
            ["||one.example^", "||two.example^", "||three.example^", "||four.example^", "||five.example^", "###banner"]
        );
        // One that is never closed, or was never open, leaves the rest as it was.
        assert_eq!(lines("!#endif\na\n!#if env_firefox\nb\n").collect::<Vec<_>>(), ["a"]);
    }

    #[test]
    fn options_begin_after_the_address() {
        for (line, pattern, rest) in [
            ("||a.example^", "||a.example^", ""),
            ("||a.example^$script,3p", "||a.example^", "script,3p"),
            ("||a.example/$file.js", "||a.example/$file.js", ""),
            ("||a.example/$file.js$~image", "||a.example/$file.js", "~image"),
            ("/^https:.*\\.js$/$script", "/^https:.*\\.js$/", "script"),
            ("||a.example^$redirect=google-analytics.com/analytics.js", "||a.example^", "redirect=google-analytics.com/analytics.js"),
            ("$removeparam=id,domain=b.example", "", "removeparam=id,domain=b.example"),
            ("||a.example^$____,script", "||a.example^", "____,script"),
        ] {
            assert_eq!(options(line), (pattern, rest), "{line}");
        }
    }

    #[test]
    fn a_list_takes_filters_back() {
        let list = |text| List { text, trusted: false, ads: false };
        let back = taken_back(&[
            list("||a.example^\n||a.example^$badfilter\n||b.example^$script,badfilter,3p\n"),
            list("!#if env_firefox\n||c.example^$badfilter\n!#endif\n"),
        ]);
        assert_eq!(back, HashSet::from(["||a.example^".to_string(), "||b.example^$script,3p".to_string()]));
    }
}
