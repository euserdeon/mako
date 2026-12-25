//! Sonari's AutoFill on a page: the list under the field with the keyboard, drawn as Mako's menus
//! are, in a glass layer of its own above the page, and the question a form that sent a password
//! leaves behind. The engine's own lists are off while Sonari draws these (`engine_settings`).
//!
//! The page's script (`autofill.js`) says what the field is and where; the list fills it back
//! through the same script. What is kept lives in one file sealed with the Windows account
//! (DPAPI), `%APPDATA%\MakoShell\sonari-autofill.dat`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::cupertino as cup;
use mako_ui::geom::RectF;
use mako_ui::text::FontFace;
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use serde_json::{Value, json};
use shell_core::sonari::autofill::{AutoFillStore, Field, FieldKind, Offer, PasswordOutcome, classify, origin_of, site_of};
use shell_core::sonari::settings::{SonariSettings, ThemeChoice};
use shell_core::{InterfaceTheme, SonariStrings};

use super::dialog::{Answer, Ask, AskKind, Login};
use super::menu_look::{self, Pill};
use super::scene::Scene;
use super::glass_layer::GlassLayer;
use crate::app_window::MakoAppWindow;

const ONE_LINE: f32 = 30.0;
const TWO_LINES: f32 = 44.0;
const MOST_ROWS: usize = 8;
const SHADOW: f32 = super::glass::SHADOW_PAD;
/// A user name sent on a page of its own waits this long for the password asked next.
const USER_WAITS: u64 = 600;
/// Extra words mixed into the seal, so the file is Sonari's alone to open.
const ENTROPY: &[u8] = b"mako-sonari-autofill";

/// What the engine does itself when Sonari draws AutoFill: nothing that would show its lists. Its
/// pages are light or dark as `mako` is when Sonari is; the engine knows only how Windows is.
pub(super) fn engine_settings(settings: &SonariSettings, own: bool, mako: InterfaceTheme) -> SonariSettings {
    let mut set = settings.clone();
    set.theme = match (set.theme, mako) {
        (ThemeChoice::Device, InterfaceTheme::Light) => ThemeChoice::Light,
        (ThemeChoice::Device, InterfaceTheme::Dark) => ThemeChoice::Dark,
        (chosen, _) => chosen,
    };
    if own {
        set.autofill_forms = false;
        set.save_passwords = false;
    }
    set
}

fn now() -> i64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// `%APPDATA%\MakoShell\sonari-autofill.dat`.
fn store_path() -> PathBuf {
    super::data_dir().join("sonari-autofill.dat")
}

/// The engine's own form entries, in its profile (`Web Data`).
fn engine_rows() -> Vec<(String, String, u32, i64)> {
    use rusqlite::{Connection, OpenFlags};
    let file = super::web::data_folder().join("EBWebView").join("Default").join("Web Data");
    if !file.exists() {
        return Vec::new();
    }
    // Read where it lies, as it is: the engine may hold it open.
    let uri = format!("file:{}?mode=ro&immutable=1", file.to_string_lossy().replace('\\', "/").replace('?', "%3F").replace('#', "%23"));
    let Ok(db) = Connection::open_with_flags(&uri, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI) else {
        return Vec::new();
    };
    let Ok(mut query) = db.prepare("SELECT name, value, count, date_last_used FROM autofill") else {
        return Vec::new();
    };
    let rows = query.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)? as u32, r.get::<_, i64>(3)?)));
    rows.map(|rows| rows.flatten().collect()).unwrap_or_default()
}

/// Seals `data` with the Windows account (DPAPI).
fn seal(data: &[u8]) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData};
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr().cast_mut() };
    let entropy = CRYPT_INTEGER_BLOB { cbData: ENTROPY.len() as u32, pbData: ENTROPY.as_ptr().cast_mut() };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: The blobs point at buffers that outlive the call; the output is freed below.
    unsafe {
        CryptProtectData(&input, windows::core::PCWSTR::null(), Some(&entropy), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
        let sealed = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData.cast())));
        Some(sealed)
    }
}

/// Opens what [`seal`] sealed, for this Windows account alone.
fn unseal(data: &[u8]) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData};
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr().cast_mut() };
    let entropy = CRYPT_INTEGER_BLOB { cbData: ENTROPY.len() as u32, pbData: ENTROPY.as_ptr().cast_mut() };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: As in `seal`.
    unsafe {
        CryptUnprotectData(&input, None, Some(&entropy), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
        let open = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData.cast())));
        Some(open)
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// The field with the keyboard in a page.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct PageField {
    pub tab: u64,
    /// The field's number in its page.
    pub id: u64,
    pub kind: FieldKind,
    pub name: String,
    pub origin: String,
    pub value: String,
    pub passkey_field: bool,
    /// The site asked for no typed entries here (`autocomplete="off"`): saved passwords still are.
    pub quiet: bool,
    /// Where it is, in the window's pixels.
    pub rect: RectF,
}

/// A place in the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FormsHit {
    Row(usize),
    Settings,
}

/// The list under a field, in the window's pixels.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct ListGeom {
    pub panel: RectF,
    pub canvas: RectF,
    pub rows: Vec<RectF>,
    pub settings: RectF,
    /// The rule over AutoFill Settings.
    pub rule: f32,
}

impl ListGeom {
    pub(super) fn hit(&self, x: f32, y: f32) -> Option<FormsHit> {
        if self.settings.contains(x, y) {
            return Some(FormsHit::Settings);
        }
        self.rows.iter().position(|r| r.contains(x, y)).map(FormsHit::Row)
    }
}

fn row_height(offer: &Offer) -> f32 {
    match offer {
        Offer::Entry { .. } => ONE_LINE,
        Offer::Login { .. } | Offer::Passkey => TWO_LINES,
    }
}

/// Hangs under `field` (over it when there is no room below), inside `page`.
pub(super) fn list_geometry(field: RectF, page: RectF, offers: &[Offer], s: f32) -> ListGeom {
    let (_, inset, _) = menu_look::radii(s);
    let width = field.width.clamp(280.0 * s, 420.0 * s).min(page.width - 16.0 * s).round();
    let x = field.x.min(page.right() - width - 8.0 * s).max(page.x + 8.0 * s).round();
    let heights: Vec<f32> = offers.iter().take(MOST_ROWS).map(|o| (row_height(o) * s).round()).collect();
    let rule = (menu_look::SEPARATOR * s).round();
    let settings_h = (ONE_LINE * s).round();
    let height = inset * 2.0 + heights.iter().sum::<f32>() + rule + settings_h;
    let gap = (4.0 * s).round();
    let below = field.bottom() + gap;
    let top = if below + height > page.bottom() - gap && field.y - gap - height >= page.y + gap {
        field.y - gap - height
    } else {
        below
    }
    .round();
    let mut y = top + inset;
    let rows: Vec<RectF> = heights
        .iter()
        .map(|&h| {
            let r = RectF::new(x + inset, y, width - inset * 2.0, h);
            y += h;
            r
        })
        .collect();
    let rule_y = y + rule * 0.5;
    let settings = RectF::new(x + inset, y + rule, width - inset * 2.0, settings_h);
    let panel = RectF::new(x, top, width, height);
    let pad = (SHADOW * s).round();
    ListGeom {
        panel,
        canvas: RectF::new(panel.x - pad, panel.y - pad * 0.5, panel.width + pad * 2.0, panel.height + pad * 1.5),
        rows,
        settings,
        rule: rule_y,
    }
}

/// AutoFill's state in a window.
pub(super) struct Forms {
    pub store: AutoFillStore,
    path: PathBuf,
    seen: Option<SystemTime>,
    pub field: Option<PageField>,
    pub offers: Vec<Offer>,
    /// The list is wanted (a click on the field, typing, the Down key), not only possible.
    pub wanted: bool,
    pub selected: Option<usize>,
    pub list: Option<ListGeom>,
    /// Pages holding a passkey request for their sign-in field's list.
    pub passkeys: HashSet<u64>,
    /// A user name sent per tab, for the password asked on the next page.
    users: HashMap<u64, (String, String, i64)>,
    pub pressed: Option<FormsHit>,
    /// The pointer is over one of the panels (AutoFill's or sign-in's): an arrow, not the page's.
    pub over: bool,
    pub pill: Pill,
    pub layer: Option<GlassLayer>,
    pixels: Vec<u32>,
    pub dirty: bool,
    /// What the page in front was told last: its tab, list up, a line chosen.
    told: Option<(u64, bool, bool)>,
    /// The theme the panels were drawn in: another one draws them again.
    drawn_dark: Option<bool>,
}

impl Forms {
    pub(super) fn new(layer: Option<GlassLayer>) -> Self {
        let path = store_path();
        let mut forms = Self {
            store: AutoFillStore::default(),
            seen: None,
            path,
            field: None,
            offers: Vec::new(),
            wanted: false,
            selected: None,
            list: None,
            passkeys: HashSet::new(),
            users: HashMap::new(),
            pressed: None,
            over: false,
            pill: Pill::default(),
            layer,
            pixels: Vec::new(),
            dirty: false,
            told: None,
            drawn_dark: None,
        };
        forms.load();
        forms
    }

    /// The user name sent from tab `id`, which leaves with it for another window.
    pub(super) fn take_user(&mut self, id: u64) -> Option<(String, String, i64)> {
        self.users.remove(&id)
    }

    pub(super) fn give_user(&mut self, id: u64, user: (String, String, i64)) {
        self.users.insert(id, user);
    }

    /// Sonari draws AutoFill (it has a layer above the page); else the engine keeps its own.
    pub(super) fn own(&self) -> bool {
        self.layer.is_some()
    }

    fn load(&mut self) {
        let sealed = std::fs::read(&self.path).ok();
        self.seen = modified(&self.path);
        let opened = sealed.as_ref().and_then(|bytes| unseal(bytes)).and_then(|plain| String::from_utf8(plain).ok());
        // A file that does not open (another Windows account's, or damaged) is kept aside, never
        // written over.
        if sealed.is_some() && opened.is_none() {
            let _ = std::fs::rename(&self.path, self.path.with_extension("dat.unreadable"));
            self.seen = None;
        }
        self.store = opened.map(|text| AutoFillStore::from_json(&text)).unwrap_or_default();
        if !self.store.engine_imported && self.own() {
            self.store.import_engine(&engine_rows());
            self.save();
        }
    }

    /// Reads the file again when another window wrote it.
    pub(super) fn refresh(&mut self) {
        if modified(&self.path) != self.seen {
            self.load();
        }
    }

    pub(super) fn save(&mut self) {
        let Some(sealed) = seal(self.store.to_json().as_bytes()) else {
            return;
        };
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let part = self.path.with_extension("dat.part");
        if std::fs::write(&part, sealed).is_ok() && std::fs::rename(&part, &self.path).is_ok() {
            self.seen = modified(&self.path);
        }
    }

    pub(super) fn moving(&self) -> bool {
        self.pill.moving()
    }

    pub(super) fn step(&mut self, dt: f32) {
        self.pill.step(dt);
        self.dirty = true;
    }

    /// Where the mouse is Sonari's over the page.
    pub(super) fn panel_at(&self, x: f32, y: f32) -> bool {
        self.list.as_ref().is_some_and(|g| g.panel.contains(x, y))
    }

    fn hit(&self, x: f32, y: f32) -> Option<FormsHit> {
        self.list.as_ref().filter(|g| g.panel.contains(x, y)).and_then(|g| g.hit(x, y))
    }

    /// The line `hit` is: AutoFill Settings comes after the offers.
    fn line_of(&self, hit: FormsHit) -> usize {
        match hit {
            FormsHit::Row(n) => n,
            FormsHit::Settings => self.offers.len(),
        }
    }

    pub(super) fn close_list(&mut self) {
        if self.wanted || self.selected.is_some() {
            self.wanted = false;
            self.selected = None;
            self.dirty = true;
        }
    }
}

/// The page's own description of a field, from its script's message.
fn field_of(m: &Value) -> Field {
    let text = |k: &str| m.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    Field {
        input_type: text("t").to_lowercase(),
        autocomplete: text("ac"),
        name: text("n"),
        label: text("l"),
        beside_password: m.get("pw").and_then(Value::as_bool).unwrap_or(false),
    }
}

impl super::SonariApp {
    /// Settings for the engine: its own AutoFill stays off while Sonari draws it.
    pub(super) fn engine_settings(&self) -> SonariSettings {
        // The settings have no page to fill: what the engine is told is what those that have say.
        engine_settings(&self.prefs.settings, self.forms.own() || self.is_settings(), self.appearance.interface)
    }

    /// A message from a page's script (`sonari: "af"`), from page `tab` at `source`.
    pub(super) fn page_message(&mut self, window: &mut MakoAppWindow, tab: u64, source: &str, message: &str) {
        let Ok(m) = serde_json::from_str::<Value>(message) else {
            return;
        };
        if m.get("sonari").and_then(Value::as_str) == Some("sel") {
            return self.select_asked(window, tab, &m);
        }
        if m.get("sonari").and_then(Value::as_str) == Some("quick") {
            return self.learn_quick(window, source, m.get("address").and_then(Value::as_str).unwrap_or_default());
        }
        if m.get("sonari").and_then(Value::as_str) == Some("badge") {
            return self.app_counts(window, source, &m);
        }
        if m.get("sonari").and_then(Value::as_str) != Some("af") {
            return;
        }
        let Some(origin) = origin_of(source) else {
            return;
        };
        let kind = m.get("k").and_then(Value::as_str).unwrap_or_default();
        // What is typed in the page goes to it, and not to the window.
        if matches!(kind, "focus" | "input" | "key") && Some(tab) == self.tabs.active_id() {
            self.rest_pointer();
        }
        match kind {
            "focus" => self.form_focus(tab, &origin, &m),
            "input" => self.form_input(tab, &m),
            "blur" => {
                if self.forms.field.as_ref().is_some_and(|f| f.tab == tab) {
                    self.forms.field = None;
                    self.forms.close_list();
                    self.refresh_offers();
                }
            }
            "hide" => {
                self.forms.close_list();
            }
            "key" => self.form_key(window, tab, &m),
            "submit" => self.form_submit(window, tab, &origin, &m),
            "pk" => {
                let on = m.get("on").and_then(Value::as_bool).unwrap_or(false);
                if on {
                    self.forms.passkeys.insert(tab);
                    // Without Sonari's list, or with passwords off, the engine answers it.
                    if !self.forms.own() || !self.prefs.settings.save_passwords {
                        self.forms.passkeys.remove(&tab);
                        self.web.post_json(tab, &json!({"sonari": "af", "k": "pk-engine"}).to_string());
                    }
                } else {
                    self.forms.passkeys.remove(&tab);
                }
                self.refresh_offers();
            }
            "id" => self.identity_asked(tab, &origin, &m),
            "id-abort" => self.identity_aborted(tab, m.get("id").and_then(Value::as_u64).unwrap_or(0)),
            _ => {}
        }
        self.forms.dirty = true;
        self.paint(window);
    }

    /// A field's rectangle in the page in front (CSS pixels at `dpr`), in the window's pixels.
    fn field_rect(&self, m: &Value) -> Option<RectF> {
        let r = m.get("r")?.as_array()?;
        let n = |i: usize| r.get(i).and_then(Value::as_f64).map(|v| v as f32);
        let dpr = m.get("dpr").and_then(Value::as_f64).unwrap_or(1.0) as f32 * self.web.front_dot();
        // The page's part, which is not all there is with the Web Inspector beside it.
        let page = self.web.front_part().map_or((self.layout.page.x, self.layout.page.y), |part| (part.x as f32, part.y as f32));
        Some(RectF::new(page.0 + n(0)? * dpr, page.1 + n(1)? * dpr, n(2)? * dpr, n(3)? * dpr))
    }

    /// A page's `<select>` was opened: Sonari's menu shows its list just below it.
    fn select_asked(&mut self, window: &mut MakoAppWindow, tab: u64, m: &Value) {
        if m.get("k").and_then(Value::as_str) != Some("open") {
            return;
        }
        let rows = select_rows(m);
        let chosen = m.get("at").and_then(Value::as_i64).unwrap_or(-1) as i32;
        let rect = self.field_rect(m);
        if let Some(older) = self.select_menu.take() {
            self.web.post_json(older, &json!({"sonari": "sel", "k": "pick", "i": -1}).to_string());
        }
        let (Some(rect), true) = (rect, Some(tab) == self.tabs.active_id() && !rows.is_empty()) else {
            return self.web.post_json(tab, &json!({"sonari": "sel", "k": "pick", "i": -1}).to_string());
        };
        window.release_pointer();
        self.select_menu = Some(tab);
        let builder = super::menus::select_menu(&rows, chosen);
        self.pending_menu = Some(builder.pending((rect.x, rect.bottom() + 4.0 * self.scale), shell_ui::AnchorPlacement::BelowLeft));
    }

    fn form_focus(&mut self, tab: u64, origin: &str, m: &Value) {
        if Some(tab) != self.tabs.active_id() {
            return;
        }
        self.forms.refresh();
        let field = field_of(m);
        let kind = classify(&field);
        let Some(rect) = self.field_rect(m) else {
            return;
        };
        let id = m.get("f").and_then(Value::as_u64).unwrap_or(0);
        let same = self.forms.field.as_ref().is_some_and(|f| f.tab == tab && f.id == id);
        self.forms.field = Some(PageField {
            tab,
            id,
            kind,
            name: field.name.clone(),
            origin: origin.to_string(),
            value: m.get("v").and_then(Value::as_str).unwrap_or_default().to_string(),
            passkey_field: field.takes_passkey() || kind == FieldKind::Username,
            quiet: field.keeps_nothing(),
            rect,
        });
        let click = m.get("click").and_then(Value::as_bool).unwrap_or(false);
        if click {
            // A second click on a field whose list is up puts it away, as in Chrome.
            self.forms.wanted = !(same && self.forms.list.is_some());
        } else if !same {
            self.forms.wanted = false;
        }
        self.forms.selected = None;
        self.refresh_offers();
    }

    fn form_input(&mut self, tab: u64, m: &Value) {
        let rect = self.field_rect(m);
        let Some(field) = self.forms.field.as_mut().filter(|f| f.tab == tab) else {
            return;
        };
        field.value = m.get("v").and_then(Value::as_str).unwrap_or_default().to_string();
        if let Some(rect) = rect {
            field.rect = rect;
        }
        self.forms.wanted = true;
        self.forms.selected = None;
        self.refresh_offers();
    }

    /// Works out the lines for the field in front, and closes the list when there are none.
    pub(super) fn refresh_offers(&mut self) {
        let set = &self.prefs.settings;
        self.forms.offers = match &self.forms.field {
            Some(f) if self.forms.own() && Some(f.tab) == self.tabs.active_id() => {
                let passkey = f.passkey_field && self.forms.passkeys.contains(&f.tab);
                self.forms.store.offers(f.kind, &f.name, &f.origin, &f.value, set.save_passwords, set.autofill_forms && !f.quiet, passkey)
            }
            _ => Vec::new(),
        };
        self.forms.offers.truncate(MOST_ROWS);
        if self.forms.offers.is_empty() {
            self.forms.selected = None;
        } else if let Some(n) = self.forms.selected {
            self.forms.selected = Some(n.min(self.forms.offers.len()));
        }
        self.forms.dirty = true;
    }

    fn form_key(&mut self, window: &mut MakoAppWindow, tab: u64, m: &Value) {
        if !self.forms.field.as_ref().is_some_and(|f| f.tab == tab) {
            return;
        }
        let key = m.get("key").and_then(Value::as_str).unwrap_or_default();
        let shift = m.get("shift").and_then(Value::as_bool).unwrap_or(false);
        let lines = self.forms.offers.len() + 1;
        let shown = self.forms.list.is_some();
        match key {
            "arrowdown" if !shown => {
                self.forms.wanted = true;
                self.forms.selected = None;
            }
            "arrowdown" => self.forms.selected = Some(self.forms.selected.map_or(0, |n| (n + 1) % lines)),
            "arrowup" => self.forms.selected = Some(self.forms.selected.map_or(lines - 1, |n| (n + lines - 1) % lines)),
            "pagedown" => self.forms.selected = Some(lines - 1),
            "pageup" => self.forms.selected = Some(0),
            "escape" | "tab" => self.forms.close_list(),
            "enter" => {
                if let Some(n) = self.forms.selected {
                    self.choose(window, n);
                }
            }
            "delete" if shift => {
                if let Some(n) = self.forms.selected {
                    self.forget_offer(n);
                }
            }
            _ => {}
        }
        self.forms.dirty = true;
    }

    /// Shift and Delete on a line forgets it.
    fn forget_offer(&mut self, n: usize) {
        let changed = match self.forms.offers.get(n).cloned() {
            Some(Offer::Entry { key, value }) => self.forms.store.forget_entry(&key, &value),
            Some(Offer::Login { index, .. }) if index < self.forms.store.logins.len() => {
                self.forms.store.logins.remove(index);
                true
            }
            _ => false,
        };
        if changed {
            self.forms.save();
            self.refresh_offers();
        }
    }

    /// Line `n` of the list (the last one is AutoFill Settings) was picked.
    fn choose(&mut self, window: &mut MakoAppWindow, n: usize) {
        let Some(field) = self.forms.field.clone() else {
            return;
        };
        match self.forms.offers.get(n).cloned() {
            Some(Offer::Entry { value, .. }) => {
                self.web.post_json(field.tab, &json!({"sonari": "af", "k": "fill", "f": field.id, "v": value}).to_string());
            }
            Some(Offer::Login { index, username }) => {
                let Some(login) = self.forms.store.logins.get(index).cloned() else {
                    return;
                };
                self.web.post_json(
                    field.tab,
                    &json!({"sonari": "af", "k": "login", "f": field.id, "user": username, "pass": login.password}).to_string(),
                );
                self.forms.store.used_login(&login.origin, &login.username, now());
                self.forms.save();
            }
            Some(Offer::Passkey) => {
                // Windows' dialog needs the page to have the keyboard.
                self.web.focus(field.tab);
                self.web.post_json(field.tab, &json!({"sonari": "af", "k": "passkey"}).to_string());
            }
            None => {
                self.forms.close_list();
                self.open_settings(window, super::prefs::Pane::AutoFill);
                return;
            }
        }
        self.forms.close_list();
    }

    fn form_submit(&mut self, window: &mut MakoAppWindow, tab: u64, origin: &str, m: &Value) {
        if self.forms.field.as_ref().is_some_and(|f| f.tab == tab) {
            self.forms.close_list();
        }
        // A private window keeps nothing.
        if self.private || !self.forms.own() {
            return;
        }
        self.forms.refresh();
        let set = self.prefs.settings.clone();
        let at = now();
        let sure = m.get("sure").and_then(Value::as_bool).unwrap_or(false);
        let mut changed = false;
        let mut asked = None;
        let (mut username, mut password, mut new_password) = (None, None, None);
        for item in m.get("fields").and_then(Value::as_array).into_iter().flatten() {
            let field = field_of(item);
            let value = item.get("v").and_then(Value::as_str).unwrap_or_default().to_string();
            let kind = classify(&field);
            match kind {
                FieldKind::CurrentPassword => password = Some(value),
                FieldKind::NewPassword => new_password = Some(value),
                _ => {
                    if kind == FieldKind::Username {
                        username = Some(value.clone());
                    }
                    // An e-mail signed in with is an e-mail everywhere.
                    let kind = if kind == FieldKind::Username && value.contains('@') { FieldKind::Email } else { kind };
                    if set.autofill_forms && !field.keeps_nothing() {
                        changed |= self.forms.store.remember(kind, &field.name, &value, at);
                    }
                }
            }
        }
        if let Some(user) = &username {
            self.forms.users.insert(tab, (origin.to_string(), user.clone(), at));
        }
        let secret = new_password.or(password);
        if sure
            && set.save_passwords
            && let Some(secret) = secret
        {
            let user = username
                .or_else(|| {
                    self.forms
                        .users
                        .get(&tab)
                        .filter(|(o, _, when)| o == origin && at - when <= USER_WAITS as i64)
                        .map(|(_, u, _)| u.clone())
                })
                .unwrap_or_default();
            match self.forms.store.password_outcome(origin, &user, &secret) {
                PasswordOutcome::Known => {
                    self.forms.store.used_login(origin, &user, at);
                    changed = true;
                }
                PasswordOutcome::Ignore => {}
                outcome => {
                    asked = Some(Login { origin: origin.to_string(), username: user, password: secret, update: outcome == PasswordOutcome::Update });
                }
            }
        }
        if changed {
            self.forms.save();
        }
        self.forms.dirty = true;
        if let Some(login) = asked {
            // Tried again on the same page: only the last one is asked about.
            self.sheets.retain(|s| s.ask.tab != tab || !matches!(s.ask.kind, AskKind::Password(_)));
            let ask = Ask {
                request: 0,
                tab,
                url: origin.to_string(),
                origin: site_of(origin).to_string(),
                kind: AskKind::Password(login),
                message: String::new(),
            };
            self.ask(window, ask);
        }
    }

    /// What was said about keeping `login`.
    pub(super) fn password_answered(&mut self, login: &Login, answer: &Answer) {
        match answer {
            Answer::Allow => {
                self.forms.refresh();
                self.forms.store.save_login(&login.origin, &login.username, &login.password, now());
                self.forms.save();
            }
            Answer::Block => {
                self.forms.refresh();
                self.forms.store.never_for(&login.origin);
                self.forms.save();
            }
            _ => {}
        }
        self.forms.dirty = true;
    }

    /// Clearing history takes the typed entries of that time with it; saved passwords stay, as
    /// Safari keeps them apart from history.
    pub(super) fn forget_form_entries(&mut self, since: Option<i64>) {
        self.forms.refresh();
        let before = self.forms.store.entries.len();
        match since {
            None => self.forms.store.entries.clear(),
            Some(since) => self.forms.store.entries.retain(|e| e.last < since),
        }
        if self.forms.store.entries.len() != before {
            self.forms.save();
            self.refresh_offers();
        }
    }

    /// The tab in front changed or its page started another: what belonged to the old one goes.
    pub(super) fn forms_page_changed(&mut self, tab: u64) {
        if self.forms.field.as_ref().is_some_and(|f| f.tab == tab) {
            self.forms.field = None;
            self.forms.close_list();
        }
        self.forms.passkeys.remove(&tab);
        self.refresh_offers();
    }

    pub(super) fn forms_tab_closed(&mut self, tab: u64) {
        self.forms_page_changed(tab);
        self.forms.users.remove(&tab);
        self.identity_tab_closed(tab);
    }

    /// Pointer over the page: true when it is over AutoFill's own panels.
    pub(super) fn forms_hover(&mut self, x: f32, y: f32) -> bool {
        let hit = self.forms.hit(x, y);
        let under = hit.map(|hit| self.forms.line_of(hit));
        // Off the lines, the last one stays.
        let chosen = self.forms.selected;
        let chosen = self.pointer_rest.choose(under, chosen).or(chosen);
        if chosen != self.forms.selected {
            self.forms.selected = chosen;
            self.forms.dirty = true;
        }
        // Over the sign-in list or AutoFill's: the page does not get the pointer.
        let signin = self.signin_hover(x, y);
        self.forms.over = signin || self.forms.panel_at(x, y);
        self.forms.over
    }

    pub(super) fn forms_press(&mut self, x: f32, y: f32) -> bool {
        if self.signin_press(x, y) {
            return true;
        }
        if !self.forms.panel_at(x, y) {
            return false;
        }
        self.forms.pressed = self.forms.hit(x, y);
        if let Some(hit) = self.forms.pressed {
            self.forms.selected = Some(self.forms.line_of(hit));
            self.forms.dirty = true;
        }
        true
    }

    pub(super) fn forms_release(&mut self, window: &mut MakoAppWindow, x: f32, y: f32) -> bool {
        if self.signin_release(window, x, y) {
            return true;
        }
        let Some(pressed) = self.forms.pressed.take() else {
            return false;
        };
        // Let go elsewhere: nothing.
        if self.forms.hit(x, y) == Some(pressed) {
            self.choose(window, self.forms.line_of(pressed));
        }
        self.forms.dirty = true;
        self.paint(window);
        true
    }

    /// Draws the list into AutoFill's layer, or hides it; tells the page whether
    /// its keys are the list's.
    pub(super) fn show_forms(&mut self) {
        let dark = self.dark();
        if self.forms.drawn_dark != Some(dark) {
            self.forms.drawn_dark = Some(dark);
            self.forms.dirty = true;
            self.identity.dirty = true;
        }
        self.show_signin();
        if !self.forms.dirty {
            return;
        }
        self.forms.dirty = false;
        let front = self.tabs.active_id();
        let web = self.surface() == super::Surface::Web;
        let palette = self.tokens_on(self.forms.layer.as_ref());
        let s = self.scale;
        let strings = self.strings();
        let list_up = web
            && self.forms.wanted
            && !self.forms.offers.is_empty()
            && self.forms.field.as_ref().is_some_and(|f| Some(f.tab) == front && self.layout.page.contains(f.rect.center_x(), f.rect.center_y()));
        if list_up && let Some(field) = self.forms.field.clone() {
            let geom = list_geometry(field.rect, self.layout.page, &self.forms.offers, s);
            let (w, h) = (geom.canvas.width.max(1.0) as usize, geom.canvas.height.max(1.0) as usize);
            self.forms.pixels.resize(w * h, 0);
            let local = |r: RectF| RectF::new(r.x - geom.canvas.x, r.y - geom.canvas.y, r.width, r.height);
            let aim = match self.forms.selected {
                Some(n) if n < geom.rows.len() => Some(local(geom.rows[n])),
                Some(_) => Some(local(geom.settings)),
                None => None,
            };
            self.forms.pill.aim(aim, !self.reduced_motion());
            self.scene.draw_autofill(&mut self.forms.pixels, &geom, &self.forms.offers, &self.forms.pill, strings, &palette, s);
            let glass = super::glass::panel_glass(geom.panel, geom.canvas, menu_look::radii(s).0);
            if let Some(layer) = self.forms.layer.as_mut() {
                let _ = layer.show_panel(geom.canvas.x as i32, geom.canvas.y as i32, w as u32, h as u32, &self.forms.pixels, Some(glass));
            }
            self.forms.list = Some(geom);
        } else {
            if let Some(layer) = self.forms.layer.as_mut() {
                layer.hide();
            }
            self.forms.list = None;
            self.forms.pill.reset();
        }
        // The page's keys go to the list while it is up.
        let chosen = self.forms.selected.is_some();
        let tell = self.forms.field.as_ref().map(|f| (f.tab, self.forms.list.is_some(), chosen));
        if tell != self.forms.told {
            if let Some((tab, on, sel)) = tell {
                self.web.post_json(tab, &json!({"sonari": "af", "k": "open", "on": on, "sel": sel}).to_string());
            } else if let Some((tab, true, _)) = self.forms.told {
                self.web.post_json(tab, &json!({"sonari": "af", "k": "open", "on": false, "sel": false}).to_string());
            }
            self.forms.told = tell;
        }
    }
}

impl Scene {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_autofill(
        &mut self,
        pixels: &mut [u32],
        geom: &ListGeom,
        offers: &[Offer],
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
        let (_, _, pill_radius) = menu_look::radii(s);
        pill.draw(&mut canvas, pill_radius, palette.blue);
        let body = (Typography::BODY * s).round();
        let small = (Typography::FOOTNOTE * s).round();
        for (offer, &row) in offers.iter().zip(&geom.rows) {
            let row = shift(row);
            let icon_x = row.x + 18.0 * s;
            let x = row.x + 36.0 * s;
            let room = (row.right() - x - 10.0 * s).max(4.0);
            let (glyph, title, detail) = match offer {
                Offer::Entry { value, .. } => (cup::CLOCK, value.as_str(), None),
                Offer::Login { username, .. } => (cup::LOCK_FILL, username.as_str(), Some(strings.autofill_saved_password)),
                Offer::Passkey => (cup::LOCK_SHIELD, strings.autofill_passkey, Some(strings.autofill_passkey_detail)),
            };
            // A login without a user name still says what it is.
            let title = if title.is_empty() { strings.autofill_saved_password } else { title };
            let mask = self.glyphs.mask(glyph, (13.0 * s).round() as u32);
            canvas.blit_centered_mask(mask, icon_x, row.center_y(), pill.ink(row, with_alpha(palette.primary, 0.55)));
            match detail {
                None => {
                    self.text.draw_text_in_rect(&mut canvas, title, RectF::new(x, row.y, room, row.height), FontFace::Regular, body, pill.ink(row, palette.primary));
                }
                Some(detail) => {
                    let top = RectF::new(x, row.y + 5.0 * s, room, 18.0 * s);
                    self.text.draw_text_in_rect(&mut canvas, title, top, FontFace::Regular, body, pill.ink(row, palette.primary));
                    let under = RectF::new(x, row.y + 23.0 * s, room, 16.0 * s);
                    self.text.draw_text_in_rect(&mut canvas, detail, under, FontFace::Regular, small, pill.ink(row, palette.secondary));
                }
            }
        }
        let rule_y = (geom.rule - geom.canvas.y).round();
        let (_, inset, _) = menu_look::radii(s);
        canvas.fill_rect(RectF::new(panel.x + inset + 10.0 * s, rule_y, panel.width - inset * 2.0 - 20.0 * s, s.max(1.0).round()), palette.separator);
        let settings = shift(geom.settings);
        let room = RectF::new(settings.x + 36.0 * s, settings.y, settings.width - 46.0 * s, settings.height);
        self.text.draw_text_in_rect(&mut canvas, strings.autofill_settings, room, FontFace::Regular, body, pill.ink(settings, palette.secondary));
    }
}

/// The rows of a `<select>` list as the page's script sends it.
pub(super) fn select_rows(m: &Value) -> Vec<super::menus::SelectRow> {
    m["items"].as_array().map(|items| items.iter().filter_map(select_row).collect()).unwrap_or_default()
}

/// One row of a `<select>` list as the page's script sends it.
fn select_row(v: &Value) -> Option<super::menus::SelectRow> {
    use super::menus::SelectRow;
    if v.get("hr").and_then(Value::as_bool) == Some(true) {
        return Some(SelectRow::Line);
    }
    if let Some(group) = v.get("g").and_then(Value::as_str) {
        return Some(SelectRow::Group(group.to_string()));
    }
    Some(SelectRow::Option {
        label: v.get("l")?.as_str()?.to_string(),
        index: i32::try_from(v.get("i")?.as_i64()?).ok()?,
        enabled: !v.get("d").and_then(Value::as_bool).unwrap_or(false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offers() -> Vec<Offer> {
        vec![
            Offer::Login { index: 0, username: "ana".into() },
            Offer::Entry { key: "email".into(), value: "ana@example.com".into() },
            Offer::Passkey,
        ]
    }

    #[test]
    fn the_list_hangs_under_its_field_and_climbs_over_it_near_the_bottom() {
        let page = RectF::new(0.0, 80.0, 1200.0, 700.0);
        let field = RectF::new(100.0, 200.0, 300.0, 36.0);
        let g = list_geometry(field, page, &offers(), 1.0);
        assert!(g.panel.y > field.bottom(), "under the field");
        assert_eq!(g.rows.len(), 3);
        assert!(g.panel.width >= 300.0 && g.panel.width <= 420.0);
        assert!(g.rows[0].height > g.rows[1].height, "a login has two lines, an entry one");
        assert!(g.settings.y > g.rows[2].bottom(), "AutoFill Settings last, under a rule");
        assert_eq!(g.hit(g.rows[1].center_x(), g.rows[1].center_y()), Some(FormsHit::Row(1)));
        assert_eq!(g.hit(g.settings.center_x(), g.settings.center_y()), Some(FormsHit::Settings));
        let low = RectF::new(100.0, 740.0, 300.0, 36.0);
        let up = list_geometry(low, page, &offers(), 1.0);
        assert!(up.panel.bottom() < low.y, "no room below: over the field");
        let edge = list_geometry(RectF::new(1150.0, 200.0, 40.0, 30.0), page, &offers(), 2.0);
        assert!(edge.panel.right() <= page.right(), "inside the page");
    }

    #[test]
    fn the_engine_keeps_its_lists_off_while_sonari_draws_them() {
        let set = SonariSettings::default();
        let engine = engine_settings(&set, true, InterfaceTheme::Auto);
        assert!(!engine.autofill_forms && !engine.save_passwords);
        assert_eq!(engine_settings(&set, false, InterfaceTheme::Auto).autofill_forms, set.autofill_forms, "without a layer the engine keeps its own");
    }

    #[test]
    fn pages_are_as_light_or_dark_as_mako_when_sonari_is() {
        let theme = |choice, mako| engine_settings(&SonariSettings { theme: choice, ..SonariSettings::default() }, true, mako).theme;
        assert_eq!(theme(ThemeChoice::Device, InterfaceTheme::Light), ThemeChoice::Light);
        assert_eq!(theme(ThemeChoice::Device, InterfaceTheme::Dark), ThemeChoice::Dark);
        assert_eq!(theme(ThemeChoice::Device, InterfaceTheme::Auto), ThemeChoice::Device, "as Windows, which the engine follows");
        assert_eq!(theme(ThemeChoice::Dark, InterfaceTheme::Light), ThemeChoice::Dark, "Sonari's own choice goes first");
    }

    #[test]
    fn a_seal_opens_for_this_account_and_nothing_else() {
        let sealed = seal(b"{\"logins\":[]}").expect("DPAPI is there");
        assert_ne!(&sealed[..], b"{\"logins\":[]}");
        assert_eq!(unseal(&sealed).as_deref(), Some(&b"{\"logins\":[]}"[..]));
        assert!(unseal(b"not sealed").is_none());
    }

    /// Draws the list in light and dark at 1x and 2x for a look:
    /// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows sonari_autofill_snapshot -- --ignored`
    #[test]
    #[ignore]
    fn sonari_autofill_snapshot() {
        use crate::finder_fonts::Win32FontSource;
        use shell_core::Language;
        use shell_core::i18n::sonari_strings_in;
        use shell_ports::FontSourcePort;
        let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let strings = sonari_strings_in(Language::PtBr);
        for (dark, scale) in [(false, 1.0), (true, 1.0), (false, 2.0), (true, 2.0)] {
            let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
            let palette = super::super::glass_layer::inks(Palette::from_appearance(&shell_core::Appearance::default(), dark));
            let page = RectF::new(0.0, 0.0, 640.0 * scale, 420.0 * scale);
            let field = RectF::new(40.0 * scale, 20.0 * scale, 320.0 * scale, 36.0 * scale);
            let g = list_geometry(field, page, &offers(), scale);
            let mut pill = Pill::default();
            pill.aim(Some(RectF::new(g.rows[1].x - g.canvas.x, g.rows[1].y - g.canvas.y, g.rows[1].width, g.rows[1].height)), false);
            let (w, h) = (g.canvas.width as usize, g.canvas.height as usize);
            let mut px = vec![0u32; w * h];
            scene.draw_autofill(&mut px, &g, &offers(), &pill, strings, &palette, scale);
            let glass = super::super::glass::panel_glass(g.panel, g.canvas, menu_look::radii(scale).0);
            let rgb = super::super::glass_layer::picture(&px, (w, h), glass, dark, scale);
            let name = format!("sonari-autofill-{}-{}x.png", if dark { "dark" } else { "light" }, scale);
            std::fs::write(dir.join(name), crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
        }
    }
}
