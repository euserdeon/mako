//! What one site keeps on this PC, its cookies and all it stored, counted and cleared for its page
//! in the settings. Any page open asks the engine for it; with none, a hidden one is made, as for
//! the extensions.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use webview2_com::{ClearBrowsingDataCompletedHandler, GetCookiesCompletedHandler};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_PROFILE, ICoreWebView2, ICoreWebView2_2, ICoreWebView2_13, ICoreWebView2Cookie, ICoreWebView2CookieManager, ICoreWebView2Profile2,
};
use windows_core_wv::{HSTRING, Interface};

use super::web::{Note, ask_devtools, devtools, read};

/// What is asked about a site, by the name its settings go by (`example.com`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SiteAsk {
    Count(String),
    Empty(String),
    /// Every site with cookies here, and how many.
    Every,
    /// Everything of every site goes, or only what is newer than this (seconds since 1970).
    Clear(Option<i64>),
}

/// What was counted until now, and how many answers are still to come.
#[derive(Default)]
struct Tally {
    left: usize,
    cookies: usize,
    bytes: u64,
}

/// The addresses whose storage is `site`'s: with a certificate or without, and with `www.`, which
/// its settings leave out.
fn origins(site: &str) -> Vec<String> {
    let host = host_of(site);
    let named = host.contains('.') && host.parse::<std::net::Ipv4Addr>().is_err();
    let names = std::iter::once(site.to_string()).chain(named.then(|| format!("www.{site}")));
    names.flat_map(|name| [format!("https://{name}"), format!("http://{name}")]).collect()
}

/// The site without its port.
fn host_of(site: &str) -> &str {
    match site.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => host,
        _ => site,
    }
}

/// Whether a cookie of `domain` is `site`'s own, and not another's under the same name
/// (`mail.example.com` is a site of its own beside `example.com`).
fn is_of(domain: &str, site: &str) -> bool {
    let domain = domain.trim_start_matches('.');
    let domain = domain.strip_prefix("www.").unwrap_or(domain);
    domain.eq_ignore_ascii_case(host_of(site))
}

/// The site a cookie of `domain` is counted for: its name without `www.`, as the settings have it.
fn site_of(domain: &str) -> String {
    let domain = domain.trim_start_matches('.').to_ascii_lowercase();
    domain.strip_prefix("www.").map(str::to_string).unwrap_or(domain)
}

/// The cookies whose domain is `wanted`, once the engine has said them all.
fn cookies_of(manager: &ICoreWebView2CookieManager, wanted: impl Fn(&str) -> bool + 'static, done: impl FnOnce(Vec<(String, ICoreWebView2Cookie)>) + 'static) {
    let mut done = Some(done);
    let handler = GetCookiesCompletedHandler::create(Box::new(move |result, list| {
        let mut found = Vec::new();
        if let Some(list) = list.filter(|_| result.is_ok()) {
            let mut count = 0u32;
            // SAFETY: The list the engine gave.
            unsafe {
                let _ = list.Count(&mut count);
                for n in 0..count {
                    if let Ok(cookie) = list.GetValueAtIndex(n) {
                        let domain = read(|out| cookie.Domain(out));
                        if wanted(&domain) {
                            found.push((domain, cookie));
                        }
                    }
                }
            }
        }
        if let Some(done) = done.take() {
            done(found);
        }
        Ok(())
    }));
    // SAFETY: Asks this thread's profile, for the cookies of every site.
    let _ = unsafe { manager.GetCookies(&HSTRING::new(), &handler) };
}

/// Clears what the engine kept of every site, or only from `since` on.
fn clear(view: &ICoreWebView2, since: Option<i64>) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
    // SAFETY: Clears this thread's page's profile data; the answer is not needed.
    unsafe {
        let profile = view.cast::<ICoreWebView2_13>().and_then(|v| v.Profile()).and_then(|p| p.cast::<ICoreWebView2Profile2>());
        if let Ok(profile) = profile {
            let _ = match since {
                Some(since) => profile.ClearBrowsingDataInTimeRange(COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_PROFILE, since as f64, now, None),
                None => profile.ClearBrowsingDataAll(None),
            };
        }
    }
}

/// Clears all that the engine keeps in the profile of `view`; `done` hears of the end.
pub(super) fn clear_all(view: &ICoreWebView2, done: impl Fn() + 'static) {
    let done = Rc::new(done);
    let heard = done.clone();
    let handler = ClearBrowsingDataCompletedHandler::create(Box::new(move |_| {
        heard();
        Ok(())
    }));
    // SAFETY: Clears this thread's page's profile data.
    let asked = unsafe {
        let profile = view.cast::<ICoreWebView2_13>().and_then(|v| v.Profile()).and_then(|p| p.cast::<ICoreWebView2Profile2>());
        profile.and_then(|profile| profile.ClearBrowsingDataAll(&handler))
    };
    if asked.is_err() {
        done();
    }
}

/// Does `ask` through `view`; `tell` gets a [`Note::SiteKeeps`], a [`Note::SiteEmptied`] or a
/// [`Note::EverySite`].
pub(super) fn run(view: &ICoreWebView2, ask: SiteAsk, tell: impl Fn(Note) + Clone + 'static) {
    // SAFETY: Asks this thread's page for its cookies.
    let manager = unsafe { view.cast::<ICoreWebView2_2>().and_then(|v| v.CookieManager()).ok() };
    let (site, count) = match ask {
        SiteAsk::Count(site) => (site, true),
        SiteAsk::Empty(site) => (site, false),
        SiteAsk::Clear(since) => return clear(view, since),
        SiteAsk::Every => {
            let Some(manager) = manager else {
                return tell(Note::EverySite(Vec::new()));
            };
            return cookies_of(&manager, |_| true, move |cookies| {
                let mut sites = BTreeMap::<String, usize>::new();
                for (domain, _) in &cookies {
                    *sites.entry(site_of(domain)).or_default() += 1;
                }
                tell(Note::EverySite(sites.into_iter().filter(|(site, _)| !site.is_empty()).collect()));
            });
        }
    };
    let origins = origins(&site);
    let tally = Rc::new(RefCell::new(Tally { left: origins.len() + usize::from(manager.is_some()), ..Tally::default() }));
    // Told once, by the last answer to come.
    let one_more = {
        let site = site.clone();
        move |cookies: usize, bytes: u64| {
            let mut tally = tally.borrow_mut();
            tally.left -= 1;
            tally.cookies += cookies;
            tally.bytes += bytes;
            if tally.left == 0 {
                tell(if count { Note::SiteKeeps { site: site.clone(), cookies: tally.cookies, bytes: tally.bytes } } else { Note::SiteEmptied { site: site.clone() } });
            }
        }
    };
    if let Some(manager) = manager {
        let (said, deleter) = (one_more.clone(), manager.clone());
        let of = site.clone();
        cookies_of(&manager, move |domain| is_of(domain, &of), move |cookies| {
            if !count {
                for (_, cookie) in &cookies {
                    // SAFETY: A cookie the engine gave, of this profile.
                    let _ = unsafe { deleter.DeleteCookie(cookie) };
                }
            }
            said(cookies.len(), 0);
        });
    }
    for origin in origins {
        let said = one_more.clone();
        if count {
            let params = serde_json::json!({ "origin": origin }).to_string();
            ask_devtools(view, "Storage.getUsageAndQuota", &params, move |json| said(0, usage(&json)));
        } else {
            let params = serde_json::json!({ "origin": origin, "storageTypes": "all" }).to_string();
            devtools(view, "Storage.clearDataForOrigin", &params, move || said(0, 0));
        }
    }
}

/// The bytes in use, of the answer of `Storage.getUsageAndQuota`.
fn usage(json: &str) -> u64 {
    let answer: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    answer.get("usage").and_then(serde_json::Value::as_f64).map_or(0, |bytes| bytes.max(0.0) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_site_is_asked_about_at_all_its_addresses() {
        assert_eq!(origins("loja.example"), ["https://loja.example", "http://loja.example", "https://www.loja.example", "http://www.loja.example"]);
        assert_eq!(origins("localhost:3000"), ["https://localhost:3000", "http://localhost:3000"]);
        assert_eq!(origins("192.168.0.10:80"), ["https://192.168.0.10:80", "http://192.168.0.10:80"]);
    }

    #[test]
    fn only_its_own_cookies_are_a_sites() {
        for own in ["loja.example", ".loja.example", "www.loja.example", ".www.LOJA.example"] {
            assert!(is_of(own, "loja.example"), "{own}");
        }
        for other in ["conta.loja.example", "minhaloja.example", "example", ""] {
            assert!(!is_of(other, "loja.example"), "{other}");
        }
        assert!(is_of("localhost", "localhost:3000"), "cookies know no ports");
        for (domain, site) in [(".www.LOJA.example", "loja.example"), ("conta.loja.example", "conta.loja.example"), (".", "")] {
            assert_eq!(site_of(domain), site);
        }
    }

    #[test]
    fn the_space_used_is_read_from_the_answer() {
        assert_eq!(usage(r#"{"usage":20480.0,"quota":1e9,"usageBreakdown":[]}"#), 20480);
        assert_eq!(usage(""), 0, "an answer that never was");
        assert_eq!(usage(r#"{"usage":-1}"#), 0);
    }
}
