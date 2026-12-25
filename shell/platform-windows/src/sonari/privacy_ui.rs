//! What the window does for the Privacy Report: the shield's popover, the report over the
//! window, what each page was kept from, and the file the last 30 days are kept in.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::SystemTime;

use mako_ui::canvas::Canvas;
use mako_ui::geom::RectF;
use shell_core::SonariStrings;
use shell_core::i18n::sonari_strings_in;
use shell_core::sonari::fedcm::site_host;
use shell_core::sonari::is_own_page;
use shell_core::sonari::privacy::PrivacyReport;
use shell_core::sonari::settings::{SonariSettings, site_key};

use super::glide::Scrolls;
use super::guard::Wanted;
use super::privacy_panel::{self, PanelState, Standing};
use super::privacy_sheet::{self, Data, SheetState};
use super::{Damage, SonariApp, now_secs, tokens};
use crate::app_window::{MakoAppWindow, WinModifiers, vk};
use crate::comp_backdrop::{Sheet, SheetLayer};

/// The report's file, beside the library.
pub(super) const FILE: &str = "sonari-privacy.json";
/// How far an arrow key scrolls, in DIPs.
const KEY_STEP: f32 = 48.0;

#[derive(Default)]
pub(super) struct Privacy {
    report: PrivacyReport,
    path: PathBuf,
    /// When this window last read or wrote the file.
    seen: Option<SystemTime>,
    pub dirty: bool,
    /// Trackers are being kept out: said by what does it, never taken for granted.
    pub guarding: bool,
    /// The trackers each tab's page was kept from, in the order met.
    met: HashMap<u64, Vec<String>>,
    /// How many requests for ads were stopped on it.
    ads: HashMap<u64, usize>,
    /// The sites a private window lets load trackers, until it closes.
    let_through: HashSet<String>,
    /// The tab to load again once the engine has the rules it was asked for.
    reload: Option<u64>,
    panel: Option<PanelState>,
    panel_geom: Option<privacy_panel::Geom>,
    sheet: Option<SheetState>,
    sheet_geom: Option<privacy_sheet::Geom>,
    /// The popover the report turned from, in the window.
    sheet_from: Option<RectF>,
    /// Where the report shows, once it has been opened.
    layer: Option<SheetLayer>,
}

impl Privacy {
    /// Reads the file at `path`, without what is older than `days`.
    pub(super) fn load(path: PathBuf, days: Option<i64>) -> Self {
        let mut report = std::fs::read_to_string(&path).ok().and_then(|text| PrivacyReport::from_json(&text)).unwrap_or_default();
        report.prune(days, now_secs());
        Self { report, seen: super::file_stamp(&path), path, ..Self::default() }
    }

    /// The report kept at `path` is the one from now on.
    pub(super) fn turn_to(&mut self, path: PathBuf, days: Option<i64>) {
        let Self { report, path, seen, .. } = Self::load(path, days);
        (self.report, self.path, self.seen, self.dirty) = (report, path, seen, false);
    }

    pub(super) fn panel_open(&self) -> bool {
        self.panel.is_some()
    }

    /// Where the popover's list is, and how far it goes.
    pub(super) fn panel_scroll(&self) -> Option<(f32, f32)> {
        self.panel.as_ref().zip(self.panel_geom.as_ref()).map(|(panel, geom)| (panel.scroll, geom.most_scroll))
    }

    pub(super) fn scroll_panel_to(&mut self, to: f32) {
        if let Some(panel) = self.panel.as_mut() {
            panel.scroll = to;
        }
    }

    pub(super) fn report_scroll(&self) -> Option<(f32, f32)> {
        self.sheet.as_ref().zip(self.sheet_geom.as_ref()).map(|(sheet, geom)| (sheet.scroll, geom.most_scroll))
    }

    pub(super) fn scroll_report_to(&mut self, to: f32) {
        if let Some(sheet) = self.sheet.as_mut() {
            // What is under the pointer is known again once it moves.
            (sheet.scroll, sheet.hover) = (to, None);
        }
    }

    pub(super) fn report_open(&self) -> bool {
        self.sheet.is_some()
    }

    /// The window the report showed in is gone, and the report with it.
    pub(super) fn lose_layer(&mut self) {
        (self.layer, self.sheet, self.sheet_geom) = (None, None, None);
    }

    /// The device what it shows was drawn with is gone: all of it is drawn again.
    pub(super) fn draw_again(&mut self) {
        if let Some(layer) = self.layer.as_mut() {
            layer.lose_pictures();
        }
    }

    /// Whether `(x, y)` is on the report, whatever is under it.
    pub(super) fn covers(&self, x: f32, y: f32) -> bool {
        self.sheet.is_some() && self.sheet_geom.as_ref().is_some_and(|g| g.sheet.contains(x, y))
    }

    pub(super) fn moving(&self) -> bool {
        self.sheet.as_ref().is_some_and(SheetState::moving)
    }

    /// Moves the report's lines on. True when it must be drawn again.
    pub(super) fn step(&mut self, dt: f32) -> bool {
        let moving = self.moving();
        if moving && let Some(sheet) = self.sheet.as_mut() {
            sheet.step(dt);
        }
        moving
    }

    pub(super) fn forget_tab(&mut self, id: u64) {
        self.met.remove(&id);
        self.ads.remove(&id);
    }

    /// A site's name in the report: `mail.example.com` and `example.com` are one.
    fn site_of(url: &str) -> Option<String> {
        site_key(url).map(|key| site_host(&key))
    }
}

/// What the page's menu calls keeping out, on one site, what the settings say is.
pub(super) fn here(t: &SonariStrings, set: &SonariSettings) -> &'static str {
    match (set.block_trackers, set.block_ads) {
        (true, true) => t.privacy_block_here,
        (false, true) => t.privacy_block_ads_here,
        _ => t.privacy_prevent_here,
    }
}

/// What a tab going to another window met: the trackers its page was kept from, how many requests
/// for ads were stopped, and the site a private window lets load them for it.
pub(super) struct Met {
    hosts: Vec<String>,
    ads: usize,
    let_through: Option<String>,
}

impl SonariApp {
    /// What tab `id` met, out of this window.
    pub(super) fn lift_trackers(&mut self, id: u64) -> Option<Met> {
        let key = self.tabs.get(id).and_then(|tab| site_key(&tab.url));
        let let_through = key.filter(|key| self.privacy.let_through.contains(key));
        let hosts = self.privacy.met.remove(&id).unwrap_or_default();
        let ads = self.privacy.ads.remove(&id).unwrap_or_default();
        (!hosts.is_empty() || ads > 0 || let_through.is_some()).then_some(Met { hosts, ads, let_through })
    }

    pub(super) fn take_in_trackers(&mut self, id: u64, met: Met) {
        if !met.hosts.is_empty() {
            self.privacy.met.insert(id, met.hosts);
        }
        if met.ads > 0 {
            self.privacy.ads.insert(id, met.ads);
        }
        if met.let_through.is_some_and(|key| self.privacy.let_through.insert(key)) {
            self.guard_pages();
        }
    }

    /// Whether `url`'s site may load trackers, here or for good.
    pub(super) fn trackers_let(&self, url: &str) -> bool {
        self.settings().trackers_allowed(url) || site_key(url).is_some_and(|key| self.privacy.let_through.contains(&key))
    }

    /// Has the engine keep trackers out as the settings say.
    pub(super) fn guard_pages(&mut self) {
        let wanted = Wanted { trackers: self.settings().block_trackers, ads: self.settings().block_ads, sites: self.tracker_exceptions() };
        self.web.keep_out(wanted);
    }

    /// The engine keeps trackers out as asked now, or does not.
    pub(super) fn guarding_changed(&mut self, on: bool) {
        if self.privacy.guarding != on {
            self.privacy.guarding = on;
            self.mark_chrome();
        }
        if let Some(id) = self.privacy.reload.take() {
            self.reload_tab(id);
        }
    }

    /// The hosts that may load trackers, for what keeps them out.
    fn tracker_exceptions(&self) -> Vec<String> {
        let mut hosts: Vec<String> = self.settings().sites_with_trackers().map(str::to_string).collect();
        hosts.extend(self.privacy.let_through.iter().cloned());
        hosts.sort_unstable();
        hosts.dedup();
        hosts
    }

    /// Whether trackers or ads are being kept out.
    fn keeps_out(&self) -> bool {
        (self.settings().block_trackers || self.settings().block_ads) && self.privacy.guarding
    }

    /// How the page in front stands with trackers.
    fn standing(&self) -> Standing {
        let Some(tab) = self.tabs.active() else {
            return Standing::Own;
        };
        if is_own_page(&tab.url) || site_key(&tab.url).is_none() {
            Standing::Own
        } else if !self.keeps_out() {
            Standing::Off
        } else if self.trackers_let(&tab.url) {
            Standing::Allowed
        } else {
            Standing::On
        }
    }

    /// Whether the shield is lit: trackers are kept off what is in front.
    pub(super) fn shield_lit(&self) -> bool {
        match self.standing() {
            Standing::On => true,
            Standing::Own => self.keeps_out(),
            Standing::Allowed | Standing::Off => false,
        }
    }

    /// The shield was clicked: its popover opens, or closes.
    pub(super) fn toggle_privacy(&mut self, window: &mut MakoAppWindow) {
        if self.privacy.panel.is_some() {
            self.close_privacy();
            self.focus_page(window);
            return;
        }
        let Some(tab) = self.tabs.active() else {
            return;
        };
        let (id, url) = (tab.id, tab.url.clone());
        self.close_popovers();
        let standing = self.standing();
        let title = match standing {
            Standing::Own => self.strings().privacy_last_days.to_string(),
            _ => site_key(&url).unwrap_or(url),
        };
        self.privacy.panel = Some(PanelState { tab: id, title, standing, trackers: true, ads: None, open: true, scroll: 0.0, hover: None, focus: None });
        self.blur_address();
        window.take_keyboard_focus();
        self.list_dirty = true;
        self.mark_chrome();
    }

    pub(super) fn close_privacy(&mut self) {
        if self.privacy.panel.take().is_some() {
            self.privacy.panel_geom = None;
            self.list_dirty = true;
            self.mark_chrome();
        }
    }

    /// Whether `(x, y)` is on what the open popover hangs from: a click there closes it.
    pub(super) fn on_popover_button(&self, x: f32, y: f32) -> bool {
        let on = |button: Option<RectF>| button.is_some_and(|r| r.contains(x, y));
        (self.downloads_open && on(self.layout.downloads))
            || (self.privacy.panel_open() && on(self.layout.privacy))
            || (self.site_panel.is_some() && self.on_site_chips(x, y))
            || (self.translation.card.is_some() && on(self.scene.translate_chip))
            || self.on_favorites_menu_button(x, y)
    }

    /// The other things that hang over the page give their place up.
    pub(super) fn close_popovers(&mut self) {
        self.downloads_open = false;
        self.close_favorites_menu();
        self.close_site_panel();
        self.close_translate_card();
        self.close_popup();
        self.close_privacy();
    }

    /// Shows the report over the window. The popover turns into it when that is open.
    pub(super) fn open_report(&mut self, window: &mut MakoAppWindow) {
        if self.privacy.layer.is_none() {
            self.privacy.layer = window.sheet_layer();
        }
        let animated = !self.reduced_motion();
        let Some(layer) = self.privacy.layer.as_mut() else {
            return;
        };
        layer.set_animated(animated);
        self.privacy.sheet_from = self.privacy.panel_geom.as_ref().filter(|_| self.privacy.panel_open()).map(privacy_panel::Geom::in_window);
        self.close_popovers();
        self.sync_privacy();
        self.privacy.report.prune(self.settings().history_kept.days(), now_secs());
        self.privacy.sheet = Some(SheetState::new(self.report_data()));
        self.blur_address();
        window.take_keyboard_focus();
        self.leave_controls();
        self.list_dirty = true;
        self.mark_chrome();
    }

    fn close_report(&mut self, window: &mut MakoAppWindow) {
        if self.privacy.sheet.take().is_some() {
            self.privacy.sheet_geom = None;
            self.list_dirty = true;
            self.mark_chrome();
            self.focus_page(window);
            self.take_sheet_focus(window);
        }
    }

    fn report_data(&self) -> Data {
        let report = &self.privacy.report;
        let sites = report.by_site();
        let current = self
            .tabs
            .active()
            .filter(|tab| !is_own_page(&tab.url))
            .and_then(|tab| Privacy::site_of(&tab.url))
            .and_then(|site| sites.iter().find(|e| e.name == site).cloned());
        Data { summary: report.summary(), trackers: report.by_tracker(), current, sites }
    }

    /// What the report counts changed: what shows it is drawn again.
    fn privacy_changed(&mut self) {
        if self.privacy.sheet.is_some() {
            let data = self.report_data();
            if let Some(sheet) = self.privacy.sheet.as_mut() {
                sheet.data = data;
            }
        }
        if self.privacy.sheet.is_some() || self.privacy.panel.is_some() {
            self.list_dirty = true;
            self.mark_chrome();
        }
    }

    /// Tab `id` begins another page: it has met no trackers yet.
    pub(super) fn privacy_page_began(&mut self, id: u64) {
        self.privacy.forget_tab(id);
        if self.privacy.panel.as_ref().is_some_and(|p| p.tab == id) {
            self.close_privacy();
        }
    }

    /// A page of `url` was visited: the report counts its site, with trackers or without.
    pub(super) fn privacy_visited(&mut self, url: &str) {
        if !self.private
            && !is_own_page(url)
            && let Some(site) = Privacy::site_of(url)
        {
            self.privacy.report.visited(&site, now_secs());
            self.privacy.dirty = true;
        }
    }

    /// The page of tab `id` asked for something of the tracker `host`, and it was stopped.
    pub(super) fn tracker_stopped(&mut self, id: u64, host: &str) {
        if !self.settings().block_trackers {
            // It was stopped as an ad, which some of them are too.
            return self.ad_stopped(id);
        }
        let Some(site) = self.tabs.get(id).filter(|t| !is_own_page(&t.url)).and_then(|t| Privacy::site_of(&t.url)) else {
            return;
        };
        let tracker = site_host(host);
        // A site's own files are not another's: nobody follows it from place to place with them.
        if tracker == site {
            return;
        }
        let met = self.privacy.met.entry(id).or_default();
        if met.iter().any(|h| h == host) {
            return;
        }
        met.push(host.to_string());
        if !self.private && self.privacy.report.prevented(&site, &tracker, now_secs()) {
            self.privacy.dirty = true;
        }
        self.privacy_changed();
    }

    /// A request of the page of tab `id` for an ad was stopped.
    pub(super) fn ad_stopped(&mut self, id: u64) {
        if self.tabs.get(id).is_some_and(|tab| !is_own_page(&tab.url)) {
            *self.privacy.ads.entry(id).or_default() += 1;
            if self.privacy.panel.as_ref().is_some_and(|panel| panel.tab == id) {
                self.privacy_changed();
            }
        }
    }

    /// Lets the site in front load trackers, or keeps them out again, and loads its page anew.
    pub(super) fn toggle_trackers_here(&mut self, window: &mut MakoAppWindow) {
        let Some((id, url)) = self.tabs.active().filter(|t| !is_own_page(&t.url)).map(|t| (t.id, t.url.clone())) else {
            return;
        };
        let Some(key) = site_key(&url) else {
            return;
        };
        let allow = !self.trackers_let(&url);
        if self.private {
            // A private window writes nothing down about where it went.
            if allow {
                self.privacy.let_through.insert(key);
            } else {
                self.privacy.let_through.remove(&key);
            }
        } else {
            self.prefs.settings.edit_site(&url, |site| site.allow_trackers = allow);
        }
        self.close_privacy();
        // The page loads again once the engine has the new rules.
        self.privacy.reload = Some(id);
        self.settings_changed(window);
    }

    // ----- The file -----

    /// Takes in what another window wrote.
    pub(super) fn sync_privacy(&mut self) {
        let stamp = super::file_stamp(&self.privacy.path);
        if stamp.is_none() || stamp == self.privacy.seen {
            return;
        }
        if let Some(disk) = std::fs::read_to_string(&self.privacy.path).ok().and_then(|text| PrivacyReport::from_json(&text)) {
            self.privacy.report.merge(disk);
            self.privacy_changed();
        }
        self.privacy.seen = stamp;
    }

    pub(super) fn save_privacy(&mut self) {
        if self.private || !self.privacy.dirty {
            return;
        }
        self.sync_privacy();
        self.write_privacy();
    }

    fn write_privacy(&mut self) {
        self.privacy.report.prune(self.settings().history_kept.days(), now_secs());
        if let Some(json) = self.privacy.report.to_json() {
            super::write_atomically(&self.privacy.path, &json);
        }
        self.privacy.seen = super::file_stamp(&self.privacy.path);
        self.privacy.dirty = false;
        self.last_save = std::time::Instant::now();
    }

    /// The history was cleared, all of it or since a moment: the report goes with it.
    pub(super) fn clear_privacy(&mut self, since: Option<i64>) {
        self.sync_privacy();
        match since {
            Some(since) => self.privacy.report.remove_since(since, now_secs()),
            None => self.privacy.report.clear(now_secs()),
        }
        self.write_privacy();
        self.privacy_changed();
    }

    /// Visits were taken out of the history: a site with none left leaves the report too.
    pub(super) fn privacy_follow_history(&mut self) {
        let kept: HashSet<String> = self.library.history.iter().filter_map(|v| Privacy::site_of(&v.url)).collect();
        self.sync_privacy();
        let gone: Vec<String> = self.privacy.report.sites().filter(|site| !kept.contains(*site)).map(str::to_string).collect();
        if gone.is_empty() {
            return;
        }
        for site in gone {
            self.privacy.report.forget_site(&site, now_secs());
        }
        self.write_privacy();
        self.privacy_changed();
    }

    // ----- The mouse and the keyboard -----

    /// A press while the popover or the report is open. True when it was theirs.
    pub(super) fn privacy_press(&mut self, window: &mut MakoAppWindow, x: f32, y: f32) -> bool {
        if self.privacy.sheet.is_some() {
            let Some(geom) = self.privacy.sheet_geom.as_ref() else {
                return true;
            };
            if !geom.sheet.contains(x, y) {
                // The window's own buttons go on working; a click anywhere else closes it.
                if self.layout.has_chrome() && self.layout.lights.hit_button(x, y).is_some() {
                    return false;
                }
                self.close_report(window);
                return true;
            }
            let part = geom.part_at(x, y);
            if let Some(sheet) = self.privacy.sheet.as_mut() {
                sheet.pressed = part;
                sheet.focus = None;
            }
            window.capture_pointer();
            self.list_dirty = true;
            return true;
        }
        let Some((geom, state)) = self.privacy.panel_geom.as_ref().zip(self.privacy.panel.as_ref()) else {
            return false;
        };
        if !geom.contains(x, y) {
            let on_shield = self.layout.privacy.is_some_and(|r| r.contains(x, y));
            self.close_privacy();
            if on_shield {
                self.focus_page(window);
            }
            return on_shield;
        }
        let part = geom.part_at(x, y, state.scroll);
        self.activate_panel(window, part);
        true
    }

    fn activate_panel(&mut self, window: &mut MakoAppWindow, part: Option<privacy_panel::Part>) {
        match part {
            Some(privacy_panel::Part::Info) => self.open_report(window),
            Some(privacy_panel::Part::Section) => {
                if let Some(panel) = self.privacy.panel.as_mut() {
                    panel.open = !panel.open;
                    panel.scroll = 0.0;
                }
            }
            None => {}
        }
        self.list_dirty = true;
    }

    /// The button was let go over the report. True while it is open.
    pub(super) fn privacy_release(&mut self, window: &mut MakoAppWindow, x: f32, y: f32) -> bool {
        let Some(sheet) = self.privacy.sheet.as_mut() else {
            return false;
        };
        if self.chrome_state.is_capturing() {
            return false;
        }
        window.release_pointer();
        let pressed = sheet.pressed.take();
        let over = self.privacy.sheet_geom.as_ref().and_then(|g| g.part_at(x, y));
        self.list_dirty = true;
        if pressed.is_some() && pressed == over {
            self.activate_report(window, pressed);
        }
        true
    }

    fn activate_report(&mut self, window: &mut MakoAppWindow, part: Option<privacy_sheet::Part>) {
        use privacy_sheet::Part;
        let still = self.reduced_motion();
        let Some(sheet) = self.privacy.sheet.as_mut() else {
            return;
        };
        match part {
            Some(Part::Done) => return self.close_report(window),
            Some(Part::More) => sheet.more = !sheet.more,
            Some(Part::Websites) => sheet.show(false, still),
            Some(Part::Trackers) => sheet.show(true, still),
            Some(line @ (Part::Current | Part::Line(_))) => sheet.toggle(line, still),
            None => {}
        }
        self.list_dirty = true;
        self.mark_chrome();
    }

    /// The pointer moved. True while the report covers everything.
    pub(super) fn privacy_hover(&mut self, x: f32, y: f32) -> bool {
        if let Some(sheet) = self.privacy.sheet.as_mut() {
            let part = self.privacy.sheet_geom.as_ref().and_then(|g| g.part_at(x, y));
            if sheet.hover != part {
                sheet.hover = part;
                self.list_dirty = true;
            }
            return true;
        }
        if let Some((geom, panel)) = self.privacy.panel_geom.as_ref().zip(self.privacy.panel.as_mut()) {
            let part = geom.part_at(x, y, panel.scroll);
            if panel.hover != part {
                panel.hover = part;
                self.list_dirty = true;
            }
        }
        false
    }

    /// Scrolls the report, or the popover's list under `(x, y)`, by `by`. True when it was theirs.
    pub(super) fn privacy_wheel(&mut self, x: f32, y: f32, by: f32) -> bool {
        if self.privacy.sheet.is_some() {
            self.glide_by(Scrolls::Report, by);
            return true;
        }
        if self.privacy.panel.is_none() || self.privacy.panel_geom.as_ref().is_none_or(|geom| !geom.contains(x, y)) {
            return false;
        }
        self.glide_by(Scrolls::Trackers, by);
        true
    }

    /// A key while the popover or the report is open. False for a command, which closes them.
    pub(super) fn privacy_key(&mut self, window: &mut MakoAppWindow, key: u16, mods: WinModifiers) -> bool {
        if self.privacy.sheet.is_none() && self.privacy.panel.is_none() {
            return false;
        }
        if key != vk::ESCAPE && super::command_for(key, mods).is_some() {
            self.close_report(window);
            self.close_privacy();
            return false;
        }
        let step = KEY_STEP * self.scale;
        let by = match key {
            vk::DOWN => step,
            vk::UP => -step,
            vk::PAGE_DOWN | vk::PAGE_UP => {
                let page = self.privacy.sheet_geom.as_ref().map_or(step * 4.0, |g| g.view_height() * 0.85);
                if key == vk::PAGE_DOWN { page } else { -page }
            }
            vk::HOME => f32::MIN * 0.5,
            vk::END => f32::MAX * 0.5,
            _ => 0.0,
        };
        self.list_dirty = true;
        if self.privacy.sheet.is_some() {
            if by != 0.0 {
                self.glide_by(Scrolls::Report, by);
                return true;
            }
            let still = self.reduced_motion();
            match key {
                vk::ESCAPE => self.close_report(window),
                vk::TAB => {
                    let shown = self.privacy.sheet.as_mut().zip(self.privacy.sheet_geom.as_ref()).and_then(|(sheet, geom)| {
                        sheet.cycle(mods.shift);
                        Some(geom.reveal(sheet.focus?, sheet.scroll))
                    });
                    if let Some(to) = shown {
                        self.glide_to(Scrolls::Report, to);
                    }
                }
                vk::LEFT | vk::RIGHT => {
                    if let Some(sheet) = self.privacy.sheet.as_mut() {
                        sheet.show(key == vk::RIGHT, still);
                        if matches!(sheet.focus, Some(privacy_sheet::Part::Websites | privacy_sheet::Part::Trackers)) {
                            sheet.focus = Some(if key == vk::RIGHT { privacy_sheet::Part::Trackers } else { privacy_sheet::Part::Websites });
                        }
                    }
                }
                vk::ENTER | vk::SPACE => {
                    let focus = self.privacy.sheet.as_ref().and_then(|s| s.focus);
                    // With nothing chosen Return is the round button, the one it stands for.
                    let part = focus.or((key == vk::ENTER).then_some(privacy_sheet::Part::Done));
                    self.activate_report(window, part);
                }
                _ => {}
            }
            return true;
        }
        if by != 0.0 {
            self.glide_by(Scrolls::Trackers, by);
            return true;
        }
        match key {
            vk::ESCAPE => {
                self.close_privacy();
                self.focus_page(window);
            }
            vk::TAB => {
                let listed = self.privacy.panel_geom.as_ref().is_some_and(privacy_panel::Geom::has_list);
                if let Some(panel) = self.privacy.panel.as_mut() {
                    panel.cycle(listed);
                }
            }
            vk::ENTER | vk::SPACE => {
                let focus = self.privacy.panel.as_ref().and_then(|p| p.focus);
                self.activate_panel(window, focus.or((key == vk::ENTER).then_some(privacy_panel::Part::Info)));
            }
            _ => {}
        }
        true
    }

    // ----- Drawing -----

    /// Draws the report, or the popover, in the layer over the window. False when neither is open.
    pub(super) fn show_privacy(&mut self) -> bool {
        self.show_report() || self.show_privacy_panel()
    }

    fn show_report(&mut self) -> bool {
        let t = sonari_strings_in(self.lang);
        let palette = tokens(&self.appearance, self.dark());
        let Some(sheet) = self.privacy.sheet.as_mut() else {
            if let Some(layer) = self.privacy.layer.as_mut() {
                layer.hide();
            }
            return false;
        };
        let (w, h) = (self.width.max(1) as usize, self.height.max(1) as usize);
        let mut geom = privacy_sheet::geometry(&mut self.scene.text, t, sheet, w as f32, h as f32, self.scale);
        if sheet.scroll > geom.most_scroll {
            sheet.scroll = geom.most_scroll;
            geom = privacy_sheet::geometry(&mut self.scene.text, t, sheet, w as f32, h as f32, self.scale);
        }
        let (sw, sh) = (geom.sheet.width as usize, geom.sheet.height as usize);
        self.list_pixels.clear();
        self.list_pixels.resize(sw * sh, 0);
        {
            let mut canvas = Canvas::new(&mut self.list_pixels, sw, sh);
            let near = geom.seen_from(geom.sheet.x, geom.sheet.y);
            privacy_sheet::draw(&mut canvas, &mut self.scene.text, t, sheet, &near, &palette, self.scale);
        }
        let (dark, s) = (palette.dark, self.scale);
        let (fill, radius) = privacy_sheet::body(dark, s);
        let shown = Sheet {
            rect: geom.sheet,
            radius,
            from: self.privacy.sheet_from,
            home: self.layout.privacy.filter(|_| self.layout.has_chrome()),
            window: (w as f32, h as f32),
            shade: privacy_sheet::shade(dark),
            fill,
            scale: s,
        };
        if let Some(layer) = self.privacy.layer.as_mut() {
            let _ = layer.show(shown, &self.list_pixels, || privacy_sheet::edge(dark, s));
        }
        if let Some(layer) = self.top_layer.as_mut() {
            layer.give_way();
        }
        self.list = None;
        self.popover_panel = Some(RectF::new(0.0, 0.0, w as f32, h as f32));
        self.privacy.sheet_geom = Some(geom);
        true
    }

    fn show_privacy_panel(&mut self) -> bool {
        let front = self.tabs.active_id();
        let button = self.layout.privacy.filter(|_| self.layout.has_chrome() && !self.overview);
        let open = self.privacy.panel.as_ref().is_some_and(|p| Some(p.tab) == front);
        let Some(button) = button.filter(|_| open) else {
            self.privacy.panel = None;
            self.privacy.panel_geom = None;
            return false;
        };
        let standing = self.standing();
        let t = sonari_strings_in(self.lang);
        let palette = self.tokens_on(self.top_layer.as_ref());
        let none = Vec::new();
        let own = self.privacy.report.summary().trackers;
        let hosts = front.and_then(|id| self.privacy.met.get(&id)).unwrap_or(&none);
        let count = if standing == Standing::Own { own } else { hosts.len() };
        let trackers = self.settings().block_trackers;
        let ads = self.settings().block_ads.then(|| front.and_then(|id| self.privacy.ads.get(&id)).copied().unwrap_or(0));
        let Some(panel) = self.privacy.panel.as_mut() else {
            return false;
        };
        panel.standing = standing;
        (panel.trackers, panel.ads) = (trackers, ads);
        let below = self.layout.toolbar.bottom();
        let geom = privacy_panel::geometry(&mut self.scene.text, t, panel, count, button, below, self.layout.width, self.scale);
        panel.scroll = panel.scroll.min(geom.most_scroll);
        let (w, h) = (geom.layer.width as usize, geom.layer.height as usize);
        self.list_pixels.clear();
        self.list_pixels.resize(w * h, 0);
        {
            let mut canvas = Canvas::new(&mut self.list_pixels, w, h);
            privacy_panel::draw(&mut canvas, &mut self.scene.text, t, panel, &geom, hosts, count, &palette, self.scale);
        }
        let shown = geom.in_window();
        if let Some(layer) = self.top_layer.as_mut() {
            let glass = super::glass::panel_glass(shown, geom.layer, privacy_panel::radius(self.scale));
            let _ = layer.show_panel(geom.layer.x as i32, geom.layer.y as i32, w as u32, h as u32, &self.list_pixels, Some(glass));
        }
        self.list = None;
        self.popover_panel = Some(shown);
        self.privacy.panel_geom = Some(geom);
        self.damage.mark(Damage::Clean);
        true
    }
}
