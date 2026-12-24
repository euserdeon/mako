//! What one site keeps on this PC, its cookies and all it stored, counted and cleared for its page
//! in the settings. Any page open asks the engine for it; with none, a hidden one is made, as for
//! the extensions.

use std::cell::RefCell;
use std::rc::Rc;

use webview2_com::GetCookiesCompletedHandler;
use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2, ICoreWebView2_2, ICoreWebView2Cookie, ICoreWebView2CookieManager};
use windows_core_wv::{HSTRING, Interface};

use super::web::{Note, ask_devtools, devtools, read};

/// What is asked about a site, by the name its settings go by (`example.com`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SiteAsk {
    Count(String),
    Empty(String),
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

/// The cookies of `site`, once the engine has said them all.
fn cookies_of(manager: &ICoreWebView2CookieManager, site: &str, done: impl FnOnce(Vec<ICoreWebView2Cookie>) + 'static) {
    let (site, mut done) = (site.to_string(), Some(done));
    let handler = GetCookiesCompletedHandler::create(Box::new(move |result, list| {
        let mut found = Vec::new();
        if let Some(list) = list.filter(|_| result.is_ok()) {
            let mut count = 0u32;
            // SAFETY: The list the engine gave.
            unsafe {
                let _ = list.Count(&mut count);
                for n in 0..count {
                    if let Ok(cookie) = list.GetValueAtIndex(n)
                        && is_of(&read(|out| cookie.Domain(out)), &site)
                    {
                        found.push(cookie);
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

/// Does `ask` through `view`; `tell` gets a [`Note::SiteKeeps`] or a [`Note::SiteEmptied`].
pub(super) fn run(view: &ICoreWebView2, ask: SiteAsk, tell: impl Fn(Note) + Clone + 'static) {
    // SAFETY: Asks this thread's page for its cookies.
    let manager = unsafe { view.cast::<ICoreWebView2_2>().and_then(|v| v.CookieManager()).ok() };
    let (site, count) = match &ask {
        SiteAsk::Count(site) => (site.clone(), true),
        SiteAsk::Empty(site) => (site.clone(), false),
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
        cookies_of(&manager, &site, move |cookies| {
            if !count {
                for cookie in &cookies {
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
    }

    #[test]
    fn the_space_used_is_read_from_the_answer() {
        assert_eq!(usage(r#"{"usage":20480.0,"quota":1e9,"usageBreakdown":[]}"#), 20480);
        assert_eq!(usage(""), 0, "an answer that never was");
        assert_eq!(usage(r#"{"usage":-1}"#), 0);
    }
}
