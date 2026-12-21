//! The Start Page as a workspace: what it shows behind (the wallpaper, the space picture of the
//! day, a picture of the user's own, or none, softly out of focus or sharp), the system monitor,
//! the Customize menu, the shortcut added from it and its Settings button.

use shell_core::IconBitmap;
use shell_core::i18n::fill;
use shell_core::sonari::display_address;
use shell_core::sonari::settings::StartBackground;

use super::dialog::{Ask, AskKind};
use super::menus::{Action, Builder};
use super::pages::{MonitorView, StartWork};
use super::{Surface, SonariApp, now_secs};
use crate::app_window::MakoAppWindow;
use shell_ui::AnchorPlacement;

/// The largest the backdrop's picture is decoded, on a side.
const MOST_SIDE: u32 = 3840;

/// Where the backdrop's picture comes from, to know when it must be made again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct SourceKey {
    pub background: Option<StartBackground>,
    pub path: String,
    pub stamp: i64,
}

/// The Customize menu: what is behind the page, whether it is soft, and the monitor.
pub(super) fn start_menu(t: &shell_core::SonariStrings, set: &shell_core::sonari::settings::SonariSettings) -> Builder {
    let mut b = Builder::default();
    let icon = shell_ui::GlassMenuIcon::None;
    for (background, label) in [
        (StartBackground::Wallpaper, t.start_bg_wallpaper),
        (StartBackground::Space, t.start_bg_space),
        (StartBackground::Picture, t.start_bg_picture),
        (StartBackground::Plain, t.start_bg_plain),
    ] {
        let action = if background == StartBackground::Picture {
            Action::StartPicture
        } else {
            Action::StartBackground(background)
        };
        b.item_with(label, icon, None, action, set.start_background == background, true);
    }
    b.separator();
    b.item_with(t.start_soft, icon, None, Action::StartSoft, set.start_soft, set.start_background != StartBackground::Plain);
    b.item_with(t.start_monitor, icon, None, Action::StartMonitor, set.start_monitor, true);
    b
}

impl SonariApp {
    pub(super) fn open_start_menu(&mut self) {
        let Some(button) = self.surfaces.start.as_ref().map(|(_, g)| g.customize) else {
            return;
        };
        let builder = start_menu(self.strings(), self.settings());
        self.pending_menu = Some(builder.pending((button.x, button.bottom()), AnchorPlacement::Below));
    }

    /// Asks a shortcut's address and name, to add it to Favorites.
    pub(super) fn ask_shortcut(&mut self, window: &mut MakoAppWindow) {
        let Some(tab) = self.tabs.active_id() else {
            return;
        };
        let ask = Ask {
            request: 0,
            tab,
            url: String::new(),
            origin: String::new(),
            kind: AskKind::Shortcut,
            message: String::new(),
        };
        self.ask(window, ask);
    }

    /// Asks a search engine's address and name, to add it and search with it.
    pub(super) fn ask_engine(&mut self, window: &mut MakoAppWindow) {
        let Some(tab) = self.tabs.active_id() else {
            return;
        };
        let ask = Ask {
            request: 0,
            tab,
            url: String::new(),
            origin: String::new(),
            kind: AskKind::Engine,
            message: String::new(),
        };
        self.ask(window, ask);
    }

    /// The engine asked for is added and searched with from now on.
    pub(super) fn add_engine(&mut self, window: &mut MakoAppWindow, name: &str, address: &str) {
        let Some(engine) = shell_core::sonari::settings::CustomEngine::new(name, address) else {
            return;
        };
        let set = &mut self.prefs.settings;
        set.custom_engines.push(engine);
        set.custom_engine = Some(set.custom_engines.len() - 1);
        self.settings_changed(window);
        self.damage.mark(super::Damage::Full);
    }

    /// The shortcut asked for goes into Favorites, which the Start Page shows first.
    pub(super) fn add_shortcut(&mut self, name: &str, address: &str) {
        let Some(url) = self.settings().resolve_input(address.trim()) else {
            return;
        };
        let title = match name.trim() {
            "" => display_address(&url),
            name => name.to_string(),
        };
        if !self.library.is_favorite(&url) && self.library.toggle_favorite(&url, &title) {
            self.touch_library();
        }
        self.relayout();
        self.damage.mark(super::Damage::Full);
    }

    pub(super) fn set_start_background(&mut self, window: &mut MakoAppWindow, background: StartBackground) {
        self.prefs.settings.start_background = background;
        self.start_changed(window);
    }

    /// The Start Page's settings changed: its picture is made again.
    pub(super) fn start_changed(&mut self, window: &mut MakoAppWindow) {
        self.start_backdrop = None;
        self.start_source = None;
        self.settings_changed(window);
        self.damage.mark(super::Damage::Full);
    }

    /// The picture chosen for behind the Start Page.
    pub(super) fn start_picture_chosen(&mut self, window: &mut MakoAppWindow, path: &str) {
        self.prefs.settings.start_picture = path.to_string();
        self.set_start_background(window, StartBackground::Picture);
    }

    /// Where the picture behind the Start Page comes from now. The space picture is looked for
    /// when the kept one is old.
    fn source_key(&mut self, width: u32, height: u32) -> SourceKey {
        let set = self.settings();
        let (background, soft, picture) = (set.start_background, set.start_soft, set.start_picture.clone());
        match background {
            // Soft, a small picture is enough: it is blurred anyway.
            StartBackground::Wallpaper => SourceKey {
                background: Some(background),
                path: String::new(),
                stamp: if soft { 0 } else { i64::from(width) << 32 | i64::from(height) },
            },
            StartBackground::Space => {
                let now = now_secs();
                let kept = self.space.kept();
                if kept.as_ref().is_none_or(|p| !p.is_fresh(now)) && !self.private {
                    self.space.fetch(now);
                }
                let key = SourceKey {
                    background: Some(background),
                    path: kept.as_ref().map(|p| p.path.to_string_lossy().into_owned()).unwrap_or_default(),
                    stamp: kept.as_ref().map_or(0, |p| p.fetched),
                };
                self.space_picture = kept;
                key
            }
            StartBackground::Picture => SourceKey {
                background: Some(background),
                stamp: std::fs::metadata(&picture)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs() as i64),
                path: picture,
            },
            StartBackground::Plain => SourceKey { background: Some(background), ..SourceKey::default() },
        }
    }

    /// Decodes the picture behind the Start Page when where it comes from changed; kept decoded,
    /// so a resize does not decode it again.
    pub(super) fn ensure_start_source(&mut self, width: u32, height: u32) {
        let key = self.source_key(width, height);
        if self.start_source.as_ref().is_some_and(|(k, _)| *k == key) {
            return;
        }
        let most = width.max(height).clamp(320, MOST_SIDE);
        let decode = |path: &str| std::fs::read(path).ok().and_then(|b| super::image::decode_bytes(&b, most));
        let bitmap = match key.background {
            Some(StartBackground::Wallpaper) if key.stamp == 0 => self.wallpaper.thumbnail(160, 90),
            Some(StartBackground::Wallpaper) => self.wallpaper.thumbnail(width.max(1), height.max(1)),
            Some(StartBackground::Space | StartBackground::Picture) if !key.path.is_empty() => decode(&key.path),
            _ => None,
        };
        // The wallpaper may not be known yet: it is asked again then.
        let known = bitmap.is_some() || !matches!(key.background, Some(StartBackground::Wallpaper));
        self.start_source = known.then(|| (key, bitmap.unwrap_or_else(|| IconBitmap::new(1, 1, vec![0]))));
    }

    /// The space picture came (or there was none to get): the Start Page shows it.
    pub(super) fn space_arrived(&mut self) {
        if let Some(got) = self.space.take() {
            if got.is_some() {
                self.start_backdrop = None;
                self.start_source = None;
            }
            if self.surface() == Surface::Start {
                self.damage.mark(super::Damage::Full);
            }
        }
    }

    /// The monitor measures while the Start Page shows it, and not otherwise.
    pub(super) fn sync_monitor(&mut self, window: &MakoAppWindow) {
        let on = self.surface() == Surface::Start && self.settings().start_monitor && !window.is_minimized() && !self.closing;
        self.monitor.set_on(on);
        if !on {
            self.monitor_stats = None;
        }
    }

    /// A measure came: its row is drawn again, and the frames drawn since are counted.
    pub(super) fn monitor_arrived(&mut self) {
        let Some(stats) = self.monitor.take() else {
            return;
        };
        let elapsed = self.frames_since.elapsed().as_secs_f32().max(0.001);
        self.frame_rate = self.frames_drawn as f32 / elapsed;
        self.frames_drawn = 0;
        self.frames_since = std::time::Instant::now();
        self.monitor_stats = Some(stats);
        if self.surface() == Surface::Start {
            self.damage.mark(super::Damage::Monitor);
        }
    }

    /// The Start Page's workspace as it is drawn now.
    pub(super) fn start_work(&self) -> StartWork<'static> {
        let t = self.strings();
        let monitor = self.settings().start_monitor.then(|| {
            let mark = t.decimal_mark.chars().next().unwrap_or('.');
            let stats = self.monitor_stats.unwrap_or_default();
            let known = self.monitor_stats.is_some();
            let dash = || "\u{2014}".to_string();
            let memory = if known { shell_core::sonari::downloads::format_size(stats.memory, mark) } else { dash() };
            let processes = if known { stats.processes.to_string() } else { dash() };
            let cpu = if known { format!("{:.1}%", stats.cpu).replace('.', &mark.to_string()) } else { dash() };
            let frames = if known { fill(t.monitor_per_second, &[&self.frame_rate.round()]) } else { dash() };
            MonitorView {
                title: t.monitor_title,
                cells: [(t.monitor_memory, memory), (t.monitor_processes, processes), (t.monitor_cpu, cpu), (t.monitor_frames, frames)],
            }
        });
        let credit = (self.settings().start_background == StartBackground::Space).then(|| match &self.space_picture {
            Some(p) if p.credit.is_empty() => fill(t.start_space_credit, &[&p.title]),
            Some(p) => fill(t.start_space_credit_by, &[&p.title, &p.credit]),
            None => t.start_space_loading.to_string(),
        });
        StartWork {
            customize: t.start_customize,
            add_shortcut: t.start_add_shortcut,
            monitor,
            credit,
        }
    }
}
