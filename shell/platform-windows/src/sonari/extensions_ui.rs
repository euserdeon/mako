//! Extensions in the window: the Settings section, adding one (from the store's page, a file, a
//! folder or another browser) after the person agrees to what it may do, and what the engine says.

use shell_core::i18n::fill;
use shell_core::sonari::extensions::{Manifest, Reach, reach, store_id};
use shell_core::SonariStrings;

use super::dialog::{Ask, AskKind};
use super::extensions::{self, Failure, Job};
use super::prefs::{ExtensionRow, Pane};
use super::web::{ExtensionInfo, ExtensionOp};
use super::{SonariApp, browser_name};
use crate::app_window::MakoAppWindow;

/// What to choose in the dialog asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pick {
    Package,
    Folder,
    /// A picture for behind the Start Page.
    StartPicture,
    /// One for behind the page in front only; a widget's; a folder of them.
    PagePicture,
    Photo,
    Pictures,
    /// The style sheet every page gets.
    StyleSheet,
    /// A page of widgets to write, and one to read.
    SavePage,
    OpenPage,
    /// The icon of an app made of a site.
    AppIcon,
}

/// What the confirmation says an extension may do, one line each.
pub(super) fn permission_lines(t: &SonariStrings, manifest: &Manifest) -> Vec<String> {
    let mut lines = Vec::new();
    match reach(&manifest.hosts) {
        Reach::Everything => lines.push(t.ext_reach_all.to_string()),
        Reach::Sites(sites) => {
            let mut named: Vec<&str> = sites.iter().take(3).map(String::as_str).collect();
            if sites.len() > 3 {
                named.push("…");
            }
            lines.push(fill(t.ext_reach_sites, &[&named.join(", ")]));
        }
        Reach::Nothing => {}
    }
    let has = |names: &[&str]| manifest.permissions.iter().any(|p| names.contains(&p.as_str()));
    for (names, line) in [
        (&["tabs", "webNavigation"][..], t.ext_perm_tabs),
        (&["history"][..], t.ext_perm_history),
        (&["bookmarks"][..], t.ext_perm_bookmarks),
        (&["downloads"][..], t.ext_perm_downloads),
        (&["cookies"][..], t.ext_perm_cookies),
        (&["clipboardRead"][..], t.ext_perm_clipboard),
        (&["notifications"][..], t.ext_perm_notifications),
        (&["nativeMessaging", "debugger", "proxy"][..], t.ext_perm_native),
    ] {
        if has(names) {
            lines.push(line.to_string());
        }
    }
    lines
}

fn confirmation(t: &SonariStrings, manifest: &Manifest) -> String {
    let lines = permission_lines(t, manifest);
    if lines.is_empty() {
        return t.ext_perm_none.to_string();
    }
    let mut message = t.ext_can.to_string();
    for line in lines {
        message.push_str("\n•  ");
        message.push_str(&line);
    }
    message
}

impl SonariApp {
    /// The extension a store page in front offers, when it can be added here.
    pub(super) fn store_page(&self) -> Option<String> {
        let tab = self.tabs.active()?;
        (!self.private && self.overview_closed()).then(|| store_id(&tab.url)).flatten()
    }

    fn overview_closed(&self) -> bool {
        !self.overview
    }

    /// Reads what the Extensions section shows.
    pub(super) fn refresh_extensions(&mut self) {
        self.web.extensions(ExtensionOp::List);
        let t = self.strings();
        self.elsewhere = extensions::installed_elsewhere();
        self.offer_elsewhere();
        if self.private {
            self.about.extension_status = t.ext_private.to_string();
        }
    }

    /// What the other browsers' extensions show: their icons (read once), what they do, the
    /// browsers with them, and whether Sonari has each already.
    fn offer_elsewhere(&mut self) {
        let t = self.strings();
        let side = (34.0 * self.scale).round() as u32;
        let here: Vec<String> = self.engine_extensions.iter().map(|e| e.name.to_lowercase()).collect();
        let mut rows = Vec::with_capacity(self.elsewhere.len());
        for found in &self.elsewhere {
            let key = format!("from:{}", found.dir.display());
            if !self.ext_icons.contains_key(&key)
                && let Some(icon) = found.manifest.icon.as_ref().and_then(|path| {
                    let bytes = std::fs::read(found.dir.join(path)).ok()?;
                    super::image::decode_bytes(&bytes, side)
                })
            {
                self.ext_icons.insert(key.clone(), icon);
            }
            rows.push(super::prefs::OfferRow {
                name: found.manifest.name.clone(),
                description: found.manifest.description.clone(),
                browsers: found.browsers.iter().map(|b| browser_name(t, *b).to_string()).collect(),
                icon: key,
                added: here.contains(&found.manifest.name.to_lowercase()),
            });
        }
        self.about.elsewhere = rows;
    }

    /// The engine said which extensions it has.
    pub(super) fn extensions_listed(&mut self, mut list: Vec<ExtensionInfo>) {
        // Changed here: the other windows ask too.
        if std::mem::take(&mut self.extensions_changed) {
            self.shared.order(super::together::Order::Extensions);
        }
        // Only what was added here: the engine's own (its PDF viewer, its clipboard) stay out.
        list.retain(|e| extensions::folder_of(&e.id).is_some());
        list.sort_by_key(|e| e.name.to_lowercase());
        let mut proxied = false;
        self.about.listing = false;
        self.about.extensions = list
            .iter()
            .map(|e| {
                let manifest = extensions::folder_of(&e.id).and_then(|f| extensions::read_manifest(&f));
                proxied |= e.enabled && manifest.as_ref().is_some_and(|m| m.proxies);
                ExtensionRow {
                    id: e.id.clone(),
                    title: match &manifest {
                        Some(m) if !m.version.is_empty() => format!("{}  {}", e.name, m.version),
                        _ => e.name.clone(),
                    },
                    description: manifest.as_ref().map(|m| m.description.clone()).unwrap_or_default(),
                    enabled: e.enabled,
                    shown: self.prefs.settings.extension_bar.shows(&e.id),
                    can: manifest.as_ref().map(|m| permission_lines(self.strings(), m)).unwrap_or_default(),
                    page: manifest.is_some_and(|m| m.popup.is_some() || m.options.is_some()),
                }
            })
            .collect();
        if !self.private {
            self.web.set_proxied(proxied);
        }
        self.engine_extensions = list;
        self.load_extension_icons();
        self.read_extension_buttons();
        // One added from another browser shows as added there.
        self.offer_elsewhere();
        // A button comes or goes.
        self.follow_extensions();
        self.list_dirty = true;
        self.damage.mark(super::Damage::Full);
    }

    pub(super) fn set_extension_enabled(&mut self, n: usize, on: bool) {
        if let Some(ext) = self.engine_extensions.get(n) {
            self.web.extensions(ExtensionOp::Enable(ext.id.clone(), on));
            self.extensions_changed = true;
            // Shown at once; the engine says how it is when it is done.
            if let Some(row) = self.about.extensions.get_mut(n) {
                row.enabled = on;
            }
        }
    }

    /// The extensions' own icons for the settings, read from their folders once.
    fn load_extension_icons(&mut self) {
        for ext in &self.engine_extensions {
            if self.ext_icons.contains_key(&ext.id) {
                continue;
            }
            let icon = extensions::folder_of(&ext.id).and_then(|folder| {
                let path = extensions::read_manifest(&folder)?.icon?;
                let bytes = std::fs::read(folder.join(path)).ok()?;
                super::image::decode_bytes(&bytes, (32.0 * self.scale).round() as u32)
            });
            if let Some(icon) = icon {
                self.ext_icons.insert(ext.id.clone(), icon);
            }
        }
    }

    pub(super) fn open_extension_page(&mut self, window: &mut MakoAppWindow, n: usize) {
        let Some(ext) = self.engine_extensions.get(n) else {
            return;
        };
        let page = extensions::folder_of(&ext.id)
            .and_then(|f| extensions::read_manifest(&f))
            .and_then(|m| m.popup.or(m.options));
        if let Some(page) = page {
            let url = format!("chrome-extension://{}/{page}", ext.id);
            self.open_tab(window, &url, true);
        }
    }

    pub(super) fn remove_extension(&mut self, n: usize) {
        if let Some(ext) = self.engine_extensions.get(n) {
            let id = ext.id.clone();
            self.web.extensions(ExtensionOp::Remove(id.clone()));
            self.extensions_changed = true;
            extensions::forget(&id, &self.profile);
            self.prefs.settings.extension_bar.forget(&id);
            self.forget_extension_button(&id);
        }
    }

    /// Starts getting an extension ready; the confirmation comes when it is.
    pub(super) fn add_extension(&mut self, job: Job) {
        if self.private || self.installer.busy || self.pending_install.is_some() {
            return;
        }
        let t = self.strings();
        self.about.extension_status = t.ext_working.to_string();
        self.notice = Some((t.ext_working, std::time::Instant::now()));
        self.installer.start(job);
        // The other offers wait while this one is on its way.
        self.about.adding = true;
        self.damage.mark(super::Damage::Full);
    }

    /// Adds what the store page in front offers.
    pub(super) fn add_from_store(&mut self) {
        if let Some(id) = self.store_page() {
            let engine = super::web::engine_version();
            let major = engine.split('.').next().filter(|m| !m.is_empty()).unwrap_or("130");
            self.add_extension(Job::Store(id, format!("{major}.0.0.0")));
        }
    }

    pub(super) fn add_from_elsewhere(&mut self, n: usize) {
        if let Some(found) = self.elsewhere.get(n) {
            let job = Job::Folder(found.dir.clone());
            self.add_extension(job);
        }
    }

    /// An extension is ready, or could not be: asks to add it.
    pub(super) fn extension_ready(&mut self, window: &mut MakoAppWindow) {
        let Some(done) = self.installer.take() else {
            return;
        };
        self.about.adding = false;
        let t = self.strings();
        match done {
            Ok(staged) => {
                let Some(tab) = self.tabs.active_id() else {
                    return extensions::discard(&staged);
                };
                self.about.extension_status.clear();
                self.notice = None;
                let ask = Ask {
                    request: 0,
                    tab,
                    url: String::new(),
                    origin: staged.manifest.name.clone(),
                    kind: AskKind::Install,
                    message: confirmation(t, &staged.manifest),
                };
                self.pending_install = Some(staged);
                self.about.adding = true;
                self.ask(window, ask);
            }
            Err(failure) => {
                let line = match failure {
                    Failure::NotAnExtension => t.ext_not_one,
                    Failure::Download => t.ext_download_failed,
                    Failure::Unpack => t.ext_unpack_failed,
                };
                self.store_answered(false, Some(line));
                self.about.extension_status = line.to_string();
                self.notice = Some((line, std::time::Instant::now()));
                self.mark_chrome();
            }
        }
        self.damage.mark(super::Damage::Full);
    }

    /// The person answered the confirmation.
    pub(super) fn finish_install(&mut self, add: bool) {
        let Some(staged) = self.pending_install.take() else {
            return;
        };
        self.about.adding = false;
        self.damage.mark(super::Damage::Full);
        self.store_answered(add, None);
        if !add {
            extensions::discard(&staged);
            return;
        }
        match extensions::keep(&staged) {
            Some(folder) => {
                self.web.extensions(ExtensionOp::Add(folder));
                self.extensions_changed = true;
            }
            None => {
                extensions::discard(&staged);
                self.about.extension_status = self.strings().ext_unpack_failed.to_string();
            }
        }
        self.damage.mark(super::Damage::Full);
    }

    pub(super) fn extension_added(&mut self, id: &str, folder: &std::path::Path) {
        extensions::remember_id(folder, id, &self.profile);
        self.forget_extension_button(id);
        let name = extensions::read_manifest(folder).map(|m| m.name).unwrap_or_default();
        let t = self.strings();
        self.about.extension_status = fill(t.ext_added, &[&name]);
        self.store_added(id, &name);
        self.damage.mark(super::Damage::Full);
    }

    pub(super) fn extension_refused(&mut self) {
        let t = self.strings();
        self.store_failed(t.ext_refused);
        self.about.extension_status = t.ext_refused.to_string();
        self.notice = Some((t.ext_refused, std::time::Instant::now()));
        self.mark_chrome();
        self.damage.mark(super::Damage::Full);
    }

    /// Opening the Extensions section reads it afresh; the one about Sonari looks for updates.
    pub(super) fn entered_pane(&mut self, pane: Pane) {
        match pane {
            Pane::Extensions => self.refresh_extensions(),
            Pane::About => self.entered_updates(),
            _ => {}
        }
    }
}
