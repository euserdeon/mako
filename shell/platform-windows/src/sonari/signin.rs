//! "Sign in with Google" and the like, as Chrome shows it at the top of a page (FedCM), drawn by
//! Sonari: a glass list of the accounts the site's identity provider knows, at the page's top
//! right. One click on an account signs in.
//!
//! The page's script hands Sonari the request instead of the engine (whose own list is plain).
//! Sonari asks the provider as Chrome does: its well-known file and configuration without
//! cookies, its accounts with the provider's own cookies (read from the engine's profile), and the
//! token with the site's origin. Whatever Sonari cannot answer (no accounts, a provider that wants
//! a page of its own, an error) goes back to the engine, which answers as it always did.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::cupertino as cup;
use mako_ui::geom::RectF;
use mako_ui::text::FontFace;
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use serde_json::{Value, json};
use shell_core::i18n::fill;
use shell_core::sonari::autofill::site_of;
use shell_core::sonari::fedcm::{
    Account, Assertion, Config, Request, assertion_body, parse_accounts, parse_assertion, parse_client_metadata,
    parse_config, site_host, trustworthy, well_known_allows, well_known_url,
};
use shell_core::{IconBitmap, SonariStrings};

use super::menu_look::{self, Pill};
use super::scene::Scene;
use crate::app_window::{AppWakeHandle, MakoAppWindow};
use super::glass_layer::GlassLayer;

const WIDTH: f32 = 360.0;
const ROW_H: f32 = 52.0;
const AVATAR: f32 = 32.0;
const SHADOW: f32 = super::glass::SHADOW_PAD;
/// A list closed with its × is not shown again on that site for so long, as Chrome waits.
const QUIET: Duration = Duration::from_secs(2 * 60 * 60);
/// Answers larger than this are not what the protocol sends.
const MOST: usize = 1 << 20;
const PICTURE_MOST: usize = 512 << 10;

/// What came back from the provider, off the window's thread.
enum Event {
    Config { tab: u64, ask: u64, config: Option<Config> },
    Cookies { tab: u64, ask: u64, account: Option<usize>, header: String },
    Accounts { tab: u64, ask: u64, found: Found },
    Token { tab: u64, ask: u64, answer: Option<Assertion> },
}

/// What the provider has for the site: its accounts, the site's privacy policy and terms, the
/// accounts' pictures and the provider's icon (undecoded).
struct Found {
    accounts: Vec<Account>,
    links: (Option<String>, Option<String>),
    pictures: Vec<Option<Vec<u8>>>,
    icon: Option<Vec<u8>>,
}

/// A page's request, while Sonari works on it.
struct Ask {
    origin: String,
    request: Request,
    config: Option<Config>,
}

/// A place in the account list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SignHit {
    Close,
    Account(usize),
    Continue,
    Privacy,
    Terms,
}

/// The account list on screen.
pub(super) struct Chooser {
    tab: u64,
    ask: u64,
    title: String,
    accounts: Vec<Account>,
    pictures: Vec<Option<IconBitmap>>,
    icon: Option<IconBitmap>,
    privacy: Option<String>,
    terms: Option<String>,
    /// The provider's site, for the disclosure.
    idp: String,
    /// The account being signed in with.
    busy: Option<usize>,
}

/// Where the list's parts are, in the window's pixels.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct ChooserGeom {
    pub panel: RectF,
    pub canvas: RectF,
    pub icon: RectF,
    pub title: Vec<(String, RectF)>,
    pub close: RectF,
    pub rule: f32,
    pub rows: Vec<RectF>,
    pub button: Option<RectF>,
    pub disclosure: Vec<(String, RectF)>,
    pub privacy: Option<RectF>,
    pub terms: Option<RectF>,
}

impl ChooserGeom {
    pub(super) fn hit(&self, x: f32, y: f32) -> Option<SignHit> {
        if !self.panel.contains(x, y) {
            return None;
        }
        if self.close.contains(x, y) {
            return Some(SignHit::Close);
        }
        if let Some(n) = self.rows.iter().position(|r| r.contains(x, y)) {
            return Some(SignHit::Account(n));
        }
        if self.button.is_some_and(|b| b.contains(x, y)) {
            return Some(SignHit::Continue);
        }
        if self.privacy.is_some_and(|r| r.contains(x, y)) {
            return Some(SignHit::Privacy);
        }
        self.terms.filter(|r| r.contains(x, y)).map(|_| SignHit::Terms)
    }
}

/// Lays the list out at the top right of `page`. `measure` gives a text's width at a size.
pub(super) fn chooser_geometry(
    page: RectF,
    s: f32,
    title: &str,
    accounts: usize,
    disclosure: Option<&str>,
    links: (Option<&str>, Option<&str>),
    measure: &mut dyn FnMut(&str, f32) -> f32,
) -> ChooserGeom {
    let (_, inset, _) = menu_look::radii(s);
    let width = (WIDTH * s).min(page.width - 24.0 * s).round();
    let x = (page.right() - width - 12.0 * s).round();
    let top = (page.y + 12.0 * s).round();
    let pad = (16.0 * s).round();
    let body = (Typography::BODY * s).round();
    let small = (Typography::FOOTNOTE * s).round();
    let line = (17.0 * s).round();
    let icon = RectF::new(x + pad, top + (14.0 * s).round(), (20.0 * s).round(), (20.0 * s).round());
    let close_side = (24.0 * s).round();
    let close = RectF::new(x + width - (12.0 * s).round() - close_side, top + (12.0 * s).round(), close_side, close_side);
    let text_x = icon.right() + (10.0 * s).round();
    let text_w = close.x - (8.0 * s).round() - text_x;
    let lines = super::dialog::wrap(title, text_w, 2, &mut |t| measure(t, body));
    let mut y = top + (15.0 * s).round();
    let title_rects: Vec<(String, RectF)> = lines
        .into_iter()
        .map(|t| {
            let r = RectF::new(text_x, y, text_w, line);
            y += line;
            (t, r)
        })
        .collect();
    let header = (y + (12.0 * s).round()).max(top + (48.0 * s).round());
    let rule = header;
    let mut y = header + (6.0 * s).round();
    let row_h = (ROW_H * s).round();
    let rows: Vec<RectF> = (0..accounts)
        .map(|_| {
            let r = RectF::new(x + inset, y, width - inset * 2.0, row_h);
            y += row_h;
            r
        })
        .collect();
    let button = (accounts == 1).then(|| {
        let b = RectF::new(x + pad, y + (6.0 * s).round(), width - pad * 2.0, (34.0 * s).round());
        y = b.bottom();
        b
    });
    let mut disclosure_rects = Vec::new();
    let (mut privacy, mut terms) = (None, None);
    if let Some(text) = disclosure {
        y += (10.0 * s).round();
        let small_line = (15.0 * s).round();
        for t in super::dialog::wrap(text, width - pad * 2.0, 4, &mut |t| measure(t, small)) {
            disclosure_rects.push((t, RectF::new(x + pad, y, width - pad * 2.0, small_line)));
            y += small_line;
        }
        if links.0.is_some() || links.1.is_some() {
            y += (4.0 * s).round();
            let mut lx = x + pad;
            if let Some(label) = links.0 {
                let w = measure(label, small).ceil();
                privacy = Some(RectF::new(lx, y, w, small_line));
                lx += w + measure(" \u{00B7} ", small).ceil();
            }
            if let Some(label) = links.1 {
                let w = measure(label, small).ceil();
                terms = Some(RectF::new(lx, y, w, small_line));
            }
            y += small_line;
        }
    }
    let bottom = (y + (12.0 * s).round()).round();
    let panel = RectF::new(x, top, width, bottom - top);
    let shadow = (SHADOW * s).round();
    ChooserGeom {
        panel,
        canvas: RectF::new(panel.x - shadow, panel.y - shadow * 0.5, panel.width + shadow * 2.0, panel.height + shadow * 1.5),
        icon,
        title: title_rects,
        close,
        rule,
        rows,
        button,
        disclosure: disclosure_rects,
        privacy,
        terms,
    }
}

/// Sign-in requests and the list of a window.
pub(super) struct Identity {
    tx: Sender<Event>,
    rx: Receiver<Event>,
    wake: AppWakeHandle,
    asks: HashMap<(u64, u64), Ask>,
    pub chooser: Option<Chooser>,
    pub geom: Option<ChooserGeom>,
    pub hover: Option<SignHit>,
    pub pressed: Option<SignHit>,
    pub pill: Pill,
    pub layer: Option<GlassLayer>,
    pixels: Vec<u32>,
    pub dirty: bool,
    /// Lists closed with their ×, by site and provider.
    quiet: HashMap<(String, String), Instant>,
    /// What Sonari says it is to the provider: Chrome, as to pages.
    agent: String,
}

impl Identity {
    pub(super) fn new(layer: Option<GlassLayer>, wake: AppWakeHandle, agent: String) -> Self {
        let (tx, rx) = channel();
        Self {
            tx,
            rx,
            wake,
            asks: HashMap::new(),
            chooser: None,
            geom: None,
            hover: None,
            pressed: None,
            pill: Pill::default(),
            layer,
            pixels: Vec::new(),
            dirty: false,
            quiet: HashMap::new(),
            agent,
        }
    }

    pub(super) fn moving(&self) -> bool {
        self.pill.moving()
    }

    pub(super) fn step(&mut self, dt: f32) {
        self.pill.step(dt);
        self.dirty = true;
    }

    fn spawn(&self, work: impl FnOnce() -> Event + Send + 'static) {
        let (tx, wake) = (self.tx.clone(), self.wake);
        let _ = std::thread::Builder::new().name("sonari-signin".into()).spawn(move || {
            let _ = tx.send(work());
            wake.wake();
        });
    }

    /// A sender for what arrives on the window's thread (the engine's cookies).
    fn teller(&self) -> impl Fn(Event) + Clone + 'static {
        let (tx, wake) = (self.tx.clone(), self.wake);
        move |event| {
            let _ = tx.send(event);
            wake.wake();
        }
    }
}

/// An answer over HTTP(S), as far as the protocol needs it.
struct Reply {
    status: u32,
    body: Vec<u8>,
    allow_origin: Option<String>,
}

/// Asks `url` with `method`, `headers` and `body`; no redirects, no cookies but those given.
/// Header names are written in lower case, as HTTP/2 sends them (they mean the same in any case).
fn fetch(url: &str, agent: &str, method: &str, headers: &[(&str, String)], body: Option<&[u8]>, most: usize) -> Option<Reply> {
    fetch_following(url, agent, method, headers, body, most, false)
}

/// As [`fetch`]; `follow` lets HTTPS redirects through (the well-known file is fetched so).
fn fetch_following(url: &str, agent: &str, method: &str, headers: &[(&str, String)], body: Option<&[u8]>, most: usize, follow: bool) -> Option<Reply> {
    use windows::Win32::Networking::WinHttp::*;
    use windows::core::{HSTRING, PCWSTR};
    struct Handle(*mut c_void);
    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: Opened below and closed once.
            let _ = unsafe { WinHttpCloseHandle(self.0) };
        }
    }
    let of = |h: *mut c_void| (!h.is_null()).then_some(Handle(h));
    let (scheme, rest) = url.split_once("://")?;
    let secure = scheme.eq_ignore_ascii_case("https");
    if !secure && !trustworthy(url) {
        return None;
    }
    let (authority, path) = rest.find('/').map_or((rest, "/"), |i| (&rest[..i], &rest[i..]));
    let path = path.split('#').next().unwrap_or("/");
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => (h, p.parse().ok()?),
        _ => (authority, if secure { 443 } else { 80 }),
    };
    let agent = HSTRING::from(agent);
    // SAFETY: Each handle is closed by its `Handle`, the last opened first; every buffer outlives
    // the call it is given to.
    unsafe {
        let session = of(WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
        WinHttpSetTimeouts(session.0, 5000, 5000, 8000, 12000).ok()?;
        let unpack = 3u32.to_ne_bytes();
        let _ = WinHttpSetOption(Some(session.0), WINHTTP_OPTION_DECOMPRESSION, Some(&unpack));
        let server = of(WinHttpConnect(session.0, &HSTRING::from(host), port, 0))?;
        let flags = if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let request = of(WinHttpOpenRequest(server.0, &HSTRING::from(method), &HSTRING::from(path), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags))?;
        // 0: never; 1: never from HTTPS to plain HTTP.
        let policy = u32::from(follow).to_ne_bytes();
        WinHttpSetOption(Some(request.0), WINHTTP_OPTION_REDIRECT_POLICY, Some(&policy)).ok()?;
        let no_cookies = WINHTTP_DISABLE_COOKIES.to_ne_bytes();
        WinHttpSetOption(Some(request.0), WINHTTP_OPTION_DISABLE_FEATURE, Some(&no_cookies)).ok()?;
        let lines: String = headers.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!("{k}: {v}\r\n")).collect();
        if !lines.is_empty() {
            let wide: Vec<u16> = lines.encode_utf16().collect();
            WinHttpAddRequestHeaders(request.0, &wide, WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE).ok()?;
        }
        let (data, len) = body.map_or((None, 0), |b| (Some(b.as_ptr().cast::<c_void>()), b.len() as u32));
        WinHttpSendRequest(request.0, None, data, len, len, 0).ok()?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).ok()?;
        let (mut status, mut size) = (0u32, 4u32);
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &mut size,
            std::ptr::null_mut(),
        )
        .ok()?;
        let mut buffer = vec![0u16; 512];
        let mut bytes = (buffer.len() * 2) as u32;
        let name = HSTRING::from("access-control-allow-origin");
        let allow_origin = WinHttpQueryHeaders(request.0, WINHTTP_QUERY_CUSTOM, &name, Some(buffer.as_mut_ptr().cast()), &mut bytes, std::ptr::null_mut())
            .ok()
            .map(|()| String::from_utf16_lossy(&buffer[..bytes as usize / 2]));
        let mut body = Vec::new();
        let mut part = vec![0u8; 32 << 10];
        loop {
            let mut read = 0;
            WinHttpReadData(request.0, part.as_mut_ptr().cast(), part.len() as u32, &mut read).ok()?;
            if read == 0 {
                break;
            }
            body.extend_from_slice(&part[..read as usize]);
            if body.len() > most {
                return None;
            }
        }
        Some(Reply { status, body, allow_origin })
    }
}

fn identity_headers(extra: &[(&'static str, String)]) -> Vec<(&'static str, String)> {
    let mut headers = vec![("accept", "application/json".to_string()), ("sec-fetch-dest", "webidentity".to_string())];
    headers.extend_from_slice(extra);
    headers
}

fn json_of(reply: Option<Reply>) -> Option<String> {
    reply.filter(|r| r.status == 200).and_then(|r| String::from_utf8(r.body).ok())
}

/// The provider's configuration, when its well-known file vouches for it.
fn find_config(config_url: &str, agent: &str) -> Option<Config> {
    let site = |url: &str| shell_core::sonari::autofill::origin_of(url).map(|o| site_host(&o));
    let well_known = well_known_url(config_url)?;
    let headers = identity_headers(&[("sec-fetch-mode", "no-cors".into()), ("sec-fetch-site", "none".into())]);
    let json = json_of(fetch(config_url, agent, "GET", &headers, None, MOST))?;
    let config = parse_config(&json, config_url)?;
    // On this machine the provider is trusted as it is: Chrome checks only real sites.
    if site(config_url).as_deref() != Some("localhost") {
        let listed = json_of(fetch_following(&well_known, agent, "GET", &headers, None, MOST, true))?;
        if !well_known_allows(&listed, config_url, &config) {
            return None;
        }
    }
    Some(config)
}

/// `cookie` header for the provider, `Sec-Fetch-Site` as the site sees the provider.
fn fetch_accounts(config: &Config, request: &Request, origin: &str, cookie: String, agent: &str) -> Found {
    let same = shell_core::sonari::autofill::origin_of(&config.accounts).map(|o| site_host(&o)) == Some(site_host(origin));
    let fetch_site = if same { "same-site" } else { "cross-site" };
    let headers = identity_headers(&[("sec-fetch-mode", "no-cors".into()), ("sec-fetch-site", fetch_site.into()), ("cookie", cookie)]);
    let accounts = json_of(fetch(&config.accounts, agent, "GET", &headers, None, MOST)).map_or_else(Vec::new, |json| parse_accounts(&json, request, config.label.as_deref()));
    let links = match (&config.client_metadata, accounts.iter().any(|a| !a.returning)) {
        (Some(url), true) => {
            let url = format!("{url}{}client_id={}", if url.contains('?') { '&' } else { '?' }, shell_core::sonari::fedcm::form_escape(&request.client_id));
            let headers = identity_headers(&[("origin", origin.to_string()), ("sec-fetch-mode", "no-cors".into()), ("sec-fetch-site", "cross-site".into())]);
            json_of(fetch(&url, agent, "GET", &headers, None, MOST)).map_or((None, None), |j| parse_client_metadata(&j))
        }
        _ => (None, None),
    };
    let picture = |url: &str| {
        let headers = [("accept", "image/*".to_string()), ("sec-fetch-dest", "image".to_string())];
        fetch(url, agent, "GET", &headers, None, PICTURE_MOST).filter(|r| r.status == 200).map(|r| r.body)
    };
    let pictures = accounts.iter().map(|a| a.picture.as_deref().and_then(picture)).collect();
    let icon = config.icon.as_deref().and_then(picture);
    Found { accounts, links, pictures, icon }
}

/// Posts the assertion; the provider must let the site read the answer (CORS).
fn fetch_token(config: &Config, body: String, origin: &str, cookie: String, agent: &str) -> Option<Assertion> {
    let headers = identity_headers(&[
        ("content-type", "application/x-www-form-urlencoded".into()),
        ("origin", origin.to_string()),
        ("sec-fetch-mode", "cors".into()),
        ("sec-fetch-site", "cross-site".into()),
        ("cookie", cookie),
    ]);
    let reply = fetch(&config.assertion, agent, "POST", &headers, Some(body.as_bytes()), MOST)?;
    if reply.allow_origin.as_deref() != Some(origin) {
        return None;
    }
    let json = json_of(Some(reply))?;
    Some(parse_assertion(&json))
}

/// A picture made round, its pixels outside the circle cleared; one smaller than `side` is
/// first made that big, so its circle is smooth.
fn round(picture: IconBitmap, side: u32) -> IconBitmap {
    let mut picture = if picture.width < side || picture.height < side {
        let mut big = vec![0u32; (side * side) as usize];
        for y in 0..side {
            for x in 0..side {
                let sx = (x * picture.width / side).min(picture.width - 1);
                let sy = (y * picture.height / side).min(picture.height - 1);
                big[(y * side + x) as usize] = picture.bgra_premul[(sy * picture.width + sx) as usize];
            }
        }
        IconBitmap::new(side, side, big)
    } else {
        picture
    };
    let (w, h) = (picture.width as f32, picture.height as f32);
    let (cx, cy, r) = (w * 0.5, h * 0.5, w.min(h) * 0.5);
    for y in 0..picture.height {
        for x in 0..picture.width {
            let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
            let cover = (r - d + 0.5).clamp(0.0, 1.0);
            if cover < 1.0 {
                let p = &mut picture.bgra_premul[(y * picture.width + x) as usize];
                let scale = |c: u32| ((c as f32) * cover).round() as u32;
                *p = (scale(*p >> 24) << 24) | (scale((*p >> 16) & 255) << 16) | (scale((*p >> 8) & 255) << 8) | scale(*p & 255);
            }
        }
    }
    picture
}

impl super::SonariApp {
    /// A page asks to sign in with an identity provider (its script's `id` message).
    pub(super) fn identity_asked(&mut self, tab: u64, origin: &str, m: &Value) {
        let ask = m.get("id").and_then(Value::as_u64).unwrap_or(0);
        let request = m.get("req").and_then(Request::from_json);
        let usable = request.as_ref().filter(|r| {
            self.identity.layer.is_some() && trustworthy(&r.config_url) && r.mediation != "silent" && r.mediation != "conditional"
        });
        let Some(request) = usable.cloned() else {
            self.identity_answer(tab, ask, json!({"engine": true}));
            return;
        };
        // One list at a time; another request is the engine's.
        if self.identity.chooser.is_some() || self.identity.asks.keys().any(|(t, _)| *t == tab) {
            self.identity_answer(tab, ask, json!({"engine": true}));
            return;
        }
        let provider = shell_core::sonari::autofill::origin_of(&request.config_url).map(|o| site_host(&o)).unwrap_or_default();
        let key = (origin.to_string(), provider);
        if request.mode != "active" && self.identity.quiet.get(&key).is_some_and(|at| at.elapsed() < QUIET) {
            self.identity_answer(tab, ask, json!({"error": true}));
            return;
        }
        let config_url = request.config_url.clone();
        self.identity.asks.insert((tab, ask), Ask { origin: origin.to_string(), request, config: None });
        let agent = self.identity.agent.clone();
        self.identity.spawn(move || Event::Config { tab, ask, config: find_config(&config_url, &agent) });
    }

    pub(super) fn identity_aborted(&mut self, tab: u64, ask: u64) {
        self.identity.asks.remove(&(tab, ask));
        if self.identity.chooser.as_ref().is_some_and(|c| c.tab == tab && c.ask == ask) {
            self.close_chooser();
        }
    }

    /// The tab's page is gone (closed, or another document): its requests go with it.
    pub(super) fn identity_tab_closed(&mut self, tab: u64) {
        self.identity.asks.retain(|(t, _), _| *t != tab);
        if self.identity.chooser.as_ref().is_some_and(|c| c.tab == tab) {
            self.close_chooser();
        }
    }

    fn identity_answer(&self, tab: u64, ask: u64, mut answer: Value) {
        answer["sonari"] = json!("af");
        answer["k"] = json!("id");
        answer["id"] = json!(ask);
        self.web.post_json(tab, &answer.to_string());
    }

    /// Back to the engine, which answers as it would have.
    fn identity_to_engine(&mut self, tab: u64, ask: u64) {
        self.identity.asks.remove(&(tab, ask));
        self.identity_answer(tab, ask, json!({"engine": true}));
    }

    fn close_chooser(&mut self) {
        self.identity.chooser = None;
        self.identity.hover = None;
        self.identity.pressed = None;
        self.identity.dirty = true;
    }

    /// What the provider said, on the window's thread.
    pub(super) fn identity_arrived(&mut self, window: &mut MakoAppWindow) {
        let events: Vec<Event> = self.identity.rx.try_iter().collect();
        if events.is_empty() {
            return;
        }
        for event in events {
            match event {
                Event::Config { tab, ask, config } => {
                    let Some(config) = config else {
                        self.identity_to_engine(tab, ask);
                        continue;
                    };
                    let Some(state) = self.identity.asks.get_mut(&(tab, ask)) else {
                        continue;
                    };
                    state.config = Some(config.clone());
                    let tell = self.identity.teller();
                    self.web.cookies(tab, &config.accounts, move |header| tell(Event::Cookies { tab, ask, account: None, header }));
                }
                Event::Cookies { tab, ask, account, header } => {
                    let Some(state) = self.identity.asks.get(&(tab, ask)) else {
                        continue;
                    };
                    let Some(config) = state.config.clone() else {
                        continue;
                    };
                    let (request, origin, agent) = (state.request.clone(), state.origin.clone(), self.identity.agent.clone());
                    match account {
                        None => self.identity.spawn(move || {
                            Event::Accounts { tab, ask, found: fetch_accounts(&config, &request, &origin, header, &agent) }
                        }),
                        Some(n) => {
                            let Some(account) = self.identity.chooser.as_ref().and_then(|c| c.accounts.get(n).cloned()) else {
                                continue;
                            };
                            let body = assertion_body(&request, &account, !account.returning);
                            self.identity.spawn(move || Event::Token { tab, ask, answer: fetch_token(&config, body, &origin, header, &agent) });
                        }
                    }
                }
                Event::Accounts { tab, ask, found: Found { accounts, links, pictures, icon } } => {
                    let Some(state) = self.identity.asks.get(&(tab, ask)) else {
                        continue;
                    };
                    if accounts.is_empty() {
                        self.identity_to_engine(tab, ask);
                        continue;
                    }
                    let strings = self.strings();
                    let rp = site_of(&state.origin).to_string();
                    let idp = state
                        .config
                        .as_ref()
                        .and_then(|c| shell_core::sonari::autofill::origin_of(&c.accounts))
                        .map(|o| site_host(&o))
                        .unwrap_or_default();
                    let title = match state.request.context.as_str() {
                        "signup" => strings.signup_title,
                        "use" => strings.use_title,
                        "continue" => strings.continue_title,
                        _ => strings.signin_title,
                    };
                    let side = (AVATAR * 2.0) as u32;
                    let pictures = pictures
                        .iter()
                        .map(|p| p.as_deref().and_then(|bytes| super::image::decode_bytes(bytes, side)).map(|p| round(p, side)))
                        .collect();
                    let icon = icon.as_deref().and_then(|bytes| super::image::decode_bytes(bytes, side)).map(|p| round(p, side));
                    self.identity.chooser = Some(Chooser {
                        tab,
                        ask,
                        title: fill(title, &[&rp, &idp]),
                        accounts,
                        pictures,
                        icon,
                        privacy: links.0,
                        terms: links.1,
                        idp,
                        busy: None,
                    });
                    self.identity.hover = None;
                    self.identity.pill.reset();
                    self.identity.dirty = true;
                }
                Event::Token { tab, ask, answer } => {
                    let config_url = self.identity.asks.get(&(tab, ask)).map(|a| a.request.config_url.clone()).unwrap_or_default();
                    if self.identity.chooser.as_ref().is_some_and(|c| c.tab == tab && c.ask == ask) {
                        self.close_chooser();
                    }
                    match answer {
                        Some(Assertion::Token(token)) => {
                            self.identity.asks.remove(&(tab, ask));
                            self.identity_answer(tab, ask, json!({"token": token, "configURL": config_url}));
                        }
                        // The provider wants its own page, or did not answer as it should: the
                        // engine asks again its own way.
                        _ => self.identity_to_engine(tab, ask),
                    }
                }
            }
        }
        self.paint(window);
    }

    fn pick_account(&mut self, n: usize) {
        let Some(chooser) = self.identity.chooser.as_mut() else {
            return;
        };
        if chooser.busy.is_some() || n >= chooser.accounts.len() {
            return;
        }
        chooser.busy = Some(n);
        let (tab, ask) = (chooser.tab, chooser.ask);
        let Some(url) = self.identity.asks.get(&(tab, ask)).and_then(|a| a.config.as_ref()).map(|c| c.assertion.clone()) else {
            return;
        };
        let tell = self.identity.teller();
        self.web.cookies(tab, &url, move |header| tell(Event::Cookies { tab, ask, account: Some(n), header }));
        self.identity.dirty = true;
    }

    /// The × closes the list: the page is told no, and the site is left alone for a while.
    fn dismiss_chooser(&mut self) {
        let Some((idp, state)) = self.refuse_chooser() else {
            return;
        };
        if let Some(state) = state {
            self.identity.quiet.insert((state.origin, idp), Instant::now());
        }
    }

    /// The window was left: the list on screen closes, and the page may ask again at once. With an
    /// account chosen it stays, until its provider has answered.
    pub(super) fn leave_chooser(&mut self) {
        let front = self.tabs.active_id();
        if self.identity.chooser.as_ref().is_some_and(|c| c.busy.is_none() && Some(c.tab) == front) {
            self.refuse_chooser();
        }
    }

    /// The page is told no and the list closes: whose accounts it had, and what was asked.
    fn refuse_chooser(&mut self) -> Option<(String, Option<Ask>)> {
        let chooser = self.identity.chooser.as_ref()?;
        let (tab, ask, idp) = (chooser.tab, chooser.ask, chooser.idp.clone());
        let state = self.identity.asks.remove(&(tab, ask));
        self.identity_answer(tab, ask, json!({"error": true}));
        self.close_chooser();
        Some((idp, state))
    }

    pub(super) fn signin_hover(&mut self, x: f32, y: f32) -> bool {
        let hit = self.identity.geom.as_ref().and_then(|g| g.hit(x, y));
        if hit != self.identity.hover {
            self.identity.hover = hit;
            self.identity.dirty = true;
        }
        self.identity.geom.as_ref().is_some_and(|g| g.panel.contains(x, y))
    }

    pub(super) fn signin_press(&mut self, x: f32, y: f32) -> bool {
        let Some(geom) = self.identity.geom.as_ref().filter(|g| g.panel.contains(x, y)) else {
            return false;
        };
        self.identity.pressed = geom.hit(x, y);
        self.identity.dirty = true;
        true
    }

    pub(super) fn signin_release(&mut self, window: &mut MakoAppWindow, x: f32, y: f32) -> bool {
        let Some(pressed) = self.identity.pressed.take() else {
            return false;
        };
        let here = self.identity.geom.as_ref().and_then(|g| g.hit(x, y));
        if here == Some(pressed) {
            match pressed {
                SignHit::Close => self.dismiss_chooser(),
                SignHit::Account(n) => self.pick_account(n),
                SignHit::Continue => self.pick_account(0),
                SignHit::Privacy | SignHit::Terms => {
                    let link = self.identity.chooser.as_ref().and_then(|c| if pressed == SignHit::Privacy { c.privacy.clone() } else { c.terms.clone() });
                    if let Some(url) = link {
                        self.open_tab(window, &url, true);
                    }
                }
            }
        }
        self.identity.dirty = true;
        self.paint(window);
        true
    }

    /// Draws the account list at the page's top right, or hides it.
    pub(super) fn show_signin(&mut self) {
        if !self.identity.dirty {
            return;
        }
        self.identity.dirty = false;
        let front = self.tabs.active_id();
        let shown = self.surface() == super::Surface::Web && self.identity.chooser.as_ref().is_some_and(|c| Some(c.tab) == front);
        if !shown {
            if let Some(layer) = self.identity.layer.as_mut() {
                layer.hide();
            }
            self.identity.geom = None;
            self.identity.pill.reset();
            return;
        }
        let Some(chooser) = self.identity.chooser.as_ref() else {
            return;
        };
        let s = self.scale;
        let palette = self.tokens_on(self.identity.layer.as_ref());
        let strings = self.strings();
        let disclosure = chooser.accounts.iter().any(|a| !a.returning).then(|| fill(strings.signin_disclosure, &[&chooser.idp]));
        let links = (chooser.privacy.as_ref().map(|_| strings.signin_privacy), chooser.terms.as_ref().map(|_| strings.signin_terms));
        let text = &mut self.scene.text;
        let geom = chooser_geometry(self.layout.page, s, &chooser.title, chooser.accounts.len(), disclosure.as_deref(), links, &mut |t, size| {
            text.measure_width(t, FontFace::Regular, size)
        });
        let local = |r: RectF| RectF::new(r.x - geom.canvas.x, r.y - geom.canvas.y, r.width, r.height);
        let aim = match self.identity.hover {
            Some(SignHit::Account(n)) if chooser.busy.is_none() => geom.rows.get(n).map(|r| local(*r)),
            _ => None,
        };
        let animated = !self.reduced_motion();
        self.identity.pill.aim(aim, animated);
        let (w, h) = (geom.canvas.width.max(1.0) as usize, geom.canvas.height.max(1.0) as usize);
        self.identity.pixels.resize(w * h, 0);
        self.scene.draw_chooser(&mut self.identity.pixels, &geom, chooser, self.identity.hover, self.identity.pressed, &self.identity.pill, strings, &palette, s);
        let glass = super::glass::panel_glass(geom.panel, geom.canvas, menu_look::radii(s).0);
        if let Some(layer) = self.identity.layer.as_mut() {
            let _ = layer.show_panel(geom.canvas.x as i32, geom.canvas.y as i32, w as u32, h as u32, &self.identity.pixels, Some(glass));
        }
        self.identity.geom = Some(geom);
    }
}

impl Scene {
    /// An account's picture, or its initial on a colour of its own (never the accent, which the
    /// pill under the pointer is).
    fn draw_avatar(&mut self, canvas: &mut Canvas<'_>, rect: RectF, picture: Option<&IconBitmap>, name: &str, s: f32) {
        const TONES: [u32; 6] = [0xFF_5E5CE6, 0xFF_30B0C7, 0xFF_FF9F0A, 0xFF_34C759, 0xFF_FF375F, 0xFF_AF52DE];
        match picture {
            Some(p) => canvas.blit_bitmap(p, rect, 1.0),
            None => {
                let tone = TONES[name.bytes().fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(usize::from(b))) % TONES.len()];
                canvas.fill_circle(rect.center_x(), rect.center_y(), rect.width * 0.5, tone);
                let initial: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
                self.text.draw_text_centered(canvas, &initial, rect, FontFace::Semibold, (15.0 * s).round(), 0xFF_FFFFFF);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_chooser(
        &mut self,
        pixels: &mut [u32],
        geom: &ChooserGeom,
        chooser: &Chooser,
        hover: Option<SignHit>,
        pressed: Option<SignHit>,
        pill: &Pill,
        strings: &SonariStrings,
        palette: &Palette,
        s: f32,
    ) {
        let (w, h) = (geom.canvas.width as usize, geom.canvas.height as usize);
        pixels.fill(0);
        let mut canvas = Canvas::new(pixels, w, h);
        let shift = |r: RectF| RectF::new(r.x - geom.canvas.x, r.y - geom.canvas.y, r.width, r.height);
        let panel = shift(geom.panel);
        let (_, inset, pill_radius) = menu_look::radii(s);
        let body = (Typography::BODY * s).round();
        let small = (Typography::FOOTNOTE * s).round();
        // The provider and what signing in does.
        let icon = shift(geom.icon);
        match &chooser.icon {
            Some(p) => canvas.blit_bitmap(p, icon, 1.0),
            None => {
                let mask = self.glyphs.mask(cup::PERSON_FILL, (14.0 * s).round() as u32);
                canvas.blit_centered_mask(mask, icon.center_x(), icon.center_y(), with_alpha(palette.primary, 0.6));
            }
        }
        for (line, rect) in &geom.title {
            self.text.draw_text_in_rect(&mut canvas, line, shift(*rect), FontFace::Semibold, body, palette.primary);
        }
        let close = shift(geom.close);
        if hover == Some(SignHit::Close) {
            let tint = with_alpha(palette.primary, if pressed == Some(SignHit::Close) { 0.16 } else { 0.10 });
            canvas.fill_circle(close.center_x(), close.center_y(), close.width * 0.5, tint);
        }
        let mask = self.glyphs.mask(cup::XMARK, (11.0 * s).round() as u32);
        canvas.blit_centered_mask(mask, close.center_x(), close.center_y(), with_alpha(palette.primary, 0.6));
        let rule = (geom.rule - geom.canvas.y).round();
        canvas.fill_rect(RectF::new(panel.x + inset + 10.0 * s, rule, panel.width - inset * 2.0 - 20.0 * s, s.max(1.0).round()), palette.separator);
        // The accounts.
        pill.draw(&mut canvas, pill_radius, palette.blue);
        for (n, (account, &row)) in chooser.accounts.iter().zip(&geom.rows).enumerate() {
            let row = shift(row);
            let faded = chooser.busy.is_some_and(|b| b != n);
            let side = (AVATAR * s).round();
            let avatar = RectF::new(row.x + 10.0 * s, (row.center_y() - side * 0.5).round(), side, side);
            self.draw_avatar(&mut canvas, avatar, chooser.pictures.get(n).and_then(Option::as_ref), &account.name, s);
            let x = avatar.right() + 12.0 * s;
            let room = (row.right() - x - 10.0 * s).max(4.0);
            let alpha = if faded { 0.45 } else { 1.0 };
            let name = RectF::new(x, row.y + 8.0 * s, room, 18.0 * s);
            self.text.draw_text_in_rect(&mut canvas, &account.name, name, FontFace::Regular, body, pill.ink(row, with_alpha(palette.primary, alpha)));
            let under = if chooser.busy == Some(n) { strings.signin_working } else { account.email.as_str() };
            let line = RectF::new(x, row.y + 27.0 * s, room, 16.0 * s);
            self.text.draw_text_in_rect(&mut canvas, under, line, FontFace::Regular, small, pill.ink(row, with_alpha(palette.secondary, alpha)));
        }
        if let (Some(button), Some(account)) = (geom.button, chooser.accounts.first()) {
            let rect = shift(button);
            let lit = hover == Some(SignHit::Continue) && chooser.busy.is_none();
            let down = lit && pressed == Some(SignHit::Continue);
            let fill_color = if down { with_alpha(palette.blue, 0.78) } else if lit { palette.blue_hover } else { palette.blue };
            canvas.fill_rounded_rect(rect, (rect.height * 0.5).round(), fill_color);
            let first = account.given_name.clone().unwrap_or_else(|| account.name.clone());
            let label = if chooser.busy.is_some() { strings.signin_working.to_string() } else { fill(strings.signin_continue_as, &[&first]) };
            self.text.draw_text_centered(&mut canvas, &label, rect, FontFace::Semibold, body, 0xFF_FFFFFF);
        }
        for (line, rect) in &geom.disclosure {
            self.text.draw_text_in_rect(&mut canvas, line, shift(*rect), FontFace::Regular, small, palette.secondary);
        }
        // Links are lit where the words round them are not: blue is lost on glass over a colour.
        let link_ink = |hit: SignHit| if hover == Some(hit) { palette.primary } else { with_alpha(palette.primary, 0.9) };
        if let Some(rect) = [(SignHit::Privacy, geom.privacy), (SignHit::Terms, geom.terms)].into_iter().find(|(hit, _)| hover == Some(*hit)).and_then(|(_, rect)| rect) {
            let rect = shift(rect);
            let under = RectF::new(rect.x, (rect.bottom() - 2.0 * s).round(), rect.width, s.max(1.0).round());
            canvas.fill_rect(under, palette.primary);
        }
        if let Some(rect) = geom.privacy {
            self.text.draw_text_in_rect(&mut canvas, strings.signin_privacy, shift(rect), FontFace::Regular, small, link_ink(SignHit::Privacy));
        }
        if let (Some(privacy), Some(terms)) = (geom.privacy, geom.terms) {
            let dot = RectF::new(shift(privacy).right(), shift(privacy).y, terms.x - privacy.right(), privacy.height);
            self.text.draw_text_centered(&mut canvas, "\u{00B7}", dot, FontFace::Regular, small, palette.secondary);
        }
        if let Some(rect) = geom.terms {
            self.text.draw_text_in_rect(&mut canvas, strings.signin_terms, shift(rect), FontFace::Regular, small, link_ink(SignHit::Terms));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measure(t: &str, size: f32) -> f32 {
        t.chars().count() as f32 * size * 0.55
    }

    #[test]
    fn the_list_sits_at_the_pages_top_right_with_a_row_per_account() {
        let page = RectF::new(0.0, 80.0, 1300.0, 700.0);
        let g = chooser_geometry(page, 1.0, "Entrar em character.ai com google.com", 2, Some("Para continuar, google.com vai compartilhar seu nome, e-mail e foto do perfil com este site."), (Some("Política de Privacidade"), Some("Termos de Serviço")), &mut measure);
        assert!((page.right() - g.panel.right() - 12.0).abs() < 1.0 && (g.panel.y - page.y - 12.0).abs() < 1.0);
        assert_eq!(g.rows.len(), 2);
        assert!(g.button.is_none(), "several accounts: a click on one signs in");
        assert!(!g.disclosure.is_empty() && g.privacy.is_some() && g.terms.is_some());
        assert!(g.terms.unwrap().x > g.privacy.unwrap().right());
        assert_eq!(g.hit(g.close.center_x(), g.close.center_y()), Some(SignHit::Close));
        assert_eq!(g.hit(g.rows[1].center_x(), g.rows[1].center_y()), Some(SignHit::Account(1)));
        assert_eq!(g.hit(page.x + 5.0, page.y + 5.0), None);
        let one = chooser_geometry(page, 2.0, "Entrar em a.com com b.com", 1, None, (None, None), &mut measure);
        let button = one.button.expect("one account: Continue as");
        assert!(button.y > one.rows[0].bottom() && one.panel.bottom() > button.bottom());
        assert_eq!(one.hit(button.center_x(), button.center_y()), Some(SignHit::Continue));
        assert!(one.disclosure.is_empty(), "a returning account needs no disclosure");
    }

    #[test]
    fn a_round_picture_keeps_its_middle_and_loses_its_corners() {
        let p = round(IconBitmap::new(8, 8, vec![0xFF_FF0000; 64]), 8);
        assert_eq!(p.bgra_premul[0], 0, "corner cleared");
        assert_eq!(p.bgra_premul[4 * 8 + 4], 0xFF_FF0000, "middle kept");
        let dot = round(IconBitmap::new(1, 1, vec![0xFF_00FF00]), 16);
        assert_eq!((dot.width, dot.bgra_premul[0], dot.bgra_premul[8 * 16 + 8]), (16, 0, 0xFF_00FF00), "a tiny picture grows round");
    }

    #[test]
    fn nothing_is_asked_of_a_provider_on_plain_http_elsewhere() {
        assert!(fetch("http://example.invalid/x", "x", "GET", &[], None, 10).is_none());
    }

    /// Google's provider passes the well-known check its own way (a redirect, then matching
    /// endpoints): `cargo test -p platform-windows google_provider_is_found -- --ignored`
    #[test]
    #[ignore]
    fn google_provider_is_found() {
        let agent = shell_core::sonari::settings::chrome_identity("159.0.0.0").0;
        let config = find_config("https://accounts.google.com/gsi/fedcm/config/passive.json", &agent).expect("Google vouches for it");
        assert_eq!(config.accounts, "https://accounts.google.com/gsi/fedcm/listaccounts");
        assert_eq!(config.label.as_deref(), Some("n"));
        assert!(config.icon.is_some());
    }

    /// Draws the list in light and dark at 1x and 2x:
    /// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows sonari_signin_snapshot -- --ignored`
    #[test]
    #[ignore]
    fn sonari_signin_snapshot() {
        use crate::finder_fonts::Win32FontSource;
        use shell_core::Language;
        use shell_core::i18n::sonari_strings_in;
        use shell_ports::FontSourcePort;
        let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let strings = sonari_strings_in(Language::PtBr);
        let account = |id: &str, name: &str, email: &str, returning: bool| Account {
            id: id.into(),
            name: name.into(),
            email: email.into(),
            given_name: name.split(' ').next().map(str::to_string),
            returning,
            ..Account::default()
        };
        for (dark, scale, many) in [(false, 1.0, true), (true, 1.0, true), (false, 2.0, false), (true, 2.0, false)] {
            let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
            let palette = super::super::glass_layer::inks(Palette::from_appearance(&shell_core::Appearance::default(), dark));
            let accounts = if many {
                vec![account("1", "Ana Teste", "ana.teste@example.com", true), account("2", "Bruno Exemplo", "bruno@example.com", false)]
            } else {
                vec![account("1", "Ana Teste", "ana.teste@example.com", false)]
            };
            let chooser = Chooser {
                tab: 1,
                ask: 1,
                title: fill(strings.signin_title, &[&"character.ai", &"google.com"]),
                pictures: vec![None; accounts.len()],
                accounts,
                icon: None,
                privacy: Some("https://character.ai/privacy".into()),
                terms: Some("https://character.ai/tos".into()),
                idp: "google.com".into(),
                busy: None,
            };
            let disclosure = fill(strings.signin_disclosure, &[&"google.com"]);
            let page = RectF::new(0.0, 0.0, 420.0 * scale, 420.0 * scale);
            let text = &mut scene.text;
            let g = chooser_geometry(page, scale, &chooser.title, chooser.accounts.len(), Some(&disclosure), (Some(strings.signin_privacy), Some(strings.signin_terms)), &mut |t, size| {
                text.measure_width(t, FontFace::Regular, size)
            });
            let mut pill = Pill::default();
            pill.aim(Some(RectF::new(g.rows[0].x - g.canvas.x, g.rows[0].y - g.canvas.y, g.rows[0].width, g.rows[0].height)), false);
            let (w, h) = (g.canvas.width as usize, g.canvas.height as usize);
            let mut px = vec![0u32; w * h];
            let hover = if many { Some(SignHit::Account(0)) } else { Some(SignHit::Continue) };
            scene.draw_chooser(&mut px, &g, &chooser, hover, None, &pill, strings, &palette, scale);
            let glass = super::super::glass::panel_glass(g.panel, g.canvas, menu_look::radii(scale).0);
            let rgb = super::super::glass_layer::picture(&px, (w, h), glass, dark, scale);
            let name = format!("sonari-signin-{}-{}x.png", if dark { "dark" } else { "light" }, scale);
            std::fs::write(dir.join(name), crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
        }
    }
}
