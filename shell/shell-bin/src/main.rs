#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Mako Shell entry point (`mako-shell.exe`): F0 Foundation + F1 Tidal Glass Dock.
//!
//! Zero `unsafe` in this binary crate; all OS interop lives strictly inside `platform-windows`.

#[cfg(not(windows))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("mako-shell currently targets Windows (Linux Wayland support is planned for F4)");
}

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    windows_app::run()
}

#[cfg(windows)]
mod windows_app {
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::mpsc::{self, Receiver, SyncSender};
    use std::sync::{Arc, OnceLock};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use anyhow::Context;
    use platform_windows::{
        AsyncWindowTracker, BarItemJob, ContextMenuAction, ContextMenuState, DockIconTargets,
        DockIpcServer, DockLaunchTrace, DockWindowEvent, DockWindowHandler, EmergencyHotkeyGuard,
        GpuDockIcon, GpuDockOverlay, LayeredDockWindow, MonitorEntry, PreferencesDraft,
        SingleInstanceGuard, SpotlightHotkeyGuard, SystemStatusWorker, TaskbarReplacementGuard,
        TopBarEffect, TopBarModalJob, TopMenuBarHost, Win32AppBarHost, Win32IconProvider,
        Win32MenuStylerGuard, Win32WindowTracker, WinEventHookGuard, WindowAnimator,
        WindowShadowGuard, WindowTopSettleAnimator, all_monitors_metrics, enable_per_monitor_v2,
        is_active_window, is_autostart_enabled, open_shell_target, primary_monitor_metrics,
        probe_monitors_window_context, query_battery_status_fast, resolve_active_app,
        run_probe_dwm_visual, set_autostart_enabled, shell_diag, shutdown_recovery_watchdog,
        spawn_launch_app, spawn_notify_settings, spawn_open_or_launch_finder, spawn_open_settings,
        system_prefers_24h_clock, system_ui_language, windows_apps_use_dark_theme,
    };
    use shell_core::{
        ActiveAppInfo, Appearance, BatteryStatus, DockCommand, DockConfig, DockModel, DockTheme,
        DockThemeMode, GlassMode, IconBitmap, Language, MenuBarConfig, MonitorMetrics,
        NetworkStatus, PowerMode, ScreenRect, TopBarItemId, TopBarSystemItem, WindowId, WindowInfo,
    };
    use shell_ipc::{
        DockMessage, FinderMessage, IpcThemeMode, default_pipe_name, send_dock_message,
    };
    use shell_ports::{AppBarHost, AppLauncher, PortError, WindowTracker};
    use shell_render::TidalGlassDockRenderer;
    use shell_ui::{
        DOCK_SHADOW_PAD_BOTTOM, DockRenderScene, DockUiState, HitResult, MENU_BAR_HEIGHT_DIP,
    };

    struct CliOptions {
        probe_dwm_visual: bool,
        reserve_appbar: bool,
        replace_taskbar_override: Option<bool>,
        theme_override: Option<DockThemeMode>,
        config_path: Option<PathBuf>,
        smoke_test_ms: Option<u64>,
    }

    impl CliOptions {
        fn parse() -> Self {
            let mut opts = Self {
                probe_dwm_visual: false,
                reserve_appbar: false,
                replace_taskbar_override: None,
                theme_override: None,
                config_path: None,
                smoke_test_ms: None,
            };
            let mut args = std::env::args().skip(1);
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--probe-dwm-visual" => opts.probe_dwm_visual = true,
                    "--reserve-appbar" => opts.reserve_appbar = true,
                    "--replace-taskbar" => opts.replace_taskbar_override = Some(true),
                    "--keep-taskbar" => opts.replace_taskbar_override = Some(false),
                    "--dark" => opts.theme_override = Some(DockThemeMode::Dark),
                    "--light" => opts.theme_override = Some(DockThemeMode::Light),
                    "--dynamic-light" => opts.theme_override = Some(DockThemeMode::DynamicLight),
                    "--dynamic-dark" => opts.theme_override = Some(DockThemeMode::DynamicDark),
                    "--config" => {
                        if let Some(p) = args.next() {
                            opts.config_path = Some(PathBuf::from(p));
                        }
                    }
                    "--smoke-test-ms" => {
                        if let Some(ms) = args.next().and_then(|v| v.parse::<u64>().ok()) {
                            opts.smoke_test_ms = Some(ms.clamp(50, 30_000));
                        }
                    }
                    _ => {}
                }
            }
            opts
        }
    }

    fn default_config_path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("MakoShell").join("dock.json")
    }

    fn sentinel_log_path() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("MakoShell").join("sentinel.log")
    }

    fn diag_log(msg: &str) {
        #[cfg(debug_assertions)]
        eprintln!("[mako-shell] {msg}");

        static LOGGER: OnceLock<SyncSender<String>> = OnceLock::new();
        let tx = LOGGER.get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel::<String>(256);
            let _ = std::thread::Builder::new()
                .name("mako-diag-log".to_string())
                .stack_size(256 * 1024)
                .spawn(move || {
                    let path = std::env::var_os("LOCALAPPDATA")
                        .map(PathBuf::from)
                        .unwrap_or_else(|| PathBuf::from("."))
                        .join("MakoShell")
                        .join("mako-shell.log");
                    if let Some(parent) = path.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    while let Ok(line) = rx.recv() {
                        let _ = std::fs::OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(&path)
                            .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
                    }
                });
            tx
        });
        let _ = tx.try_send(format!("[{}] {msg}\n", now_epoch_ms()));
    }

    fn now_epoch_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    }

    /// Lightweight watchdog thread logging any UI stall >= 250 ms without interfering with execution.
    struct SentinelGuard {
        stop: Arc<AtomicBool>,
        heartbeat_ms: Arc<AtomicU64>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl SentinelGuard {
        fn spawn() -> Self {
            let stop = Arc::new(AtomicBool::new(false));
            let heartbeat_ms = Arc::new(AtomicU64::new(now_epoch_ms()));
            let stop_bg = Arc::clone(&stop);
            let hb_bg = Arc::clone(&heartbeat_ms);

            let handle = std::thread::Builder::new()
                .name("mako-sentinel".to_string())
                .stack_size(256 * 1024)
                .spawn(move || {
                    let log_path = sentinel_log_path();
                    let mut warned_stall = false;
                    while !stop_bg.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(125));
                        if stop_bg.load(Ordering::Relaxed) {
                            break;
                        }
                        let last = hb_bg.load(Ordering::Relaxed);
                        let elapsed = now_epoch_ms().saturating_sub(last);
                        if elapsed >= 250 && !warned_stall {
                            warned_stall = true;
                            if let Some(parent) = log_path.parent() {
                                let _ = std::fs::create_dir_all(parent);
                            }
                            let line = format!(
                                "[{}] sentinel: UI heartbeat stalled for {} ms\n",
                                now_epoch_ms(),
                                elapsed
                            );
                            let _ = std::fs::OpenOptions::new()
                                .create(true)
                                .append(true)
                                .open(&log_path)
                                .and_then(|mut f| {
                                    std::io::Write::write_all(&mut f, line.as_bytes())
                                });
                        } else if elapsed < 200 {
                            warned_stall = false;
                        }
                    }
                })
                .ok();

            Self {
                stop,
                heartbeat_ms,
                handle,
            }
        }

        fn beat(&self) {
            self.heartbeat_ms.store(now_epoch_ms(), Ordering::Relaxed);
        }
    }

    impl Drop for SentinelGuard {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }

    fn hash_icon_key(key: &str) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for &b in key.as_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum HitRegionMode {
        Unset,
        Tight,
        HoverEnvelope,
    }

    struct DockAnimTelemetry {
        burst_start: Option<Instant>,
        last_frame: Option<Instant>,
        frames: u32,
        total_work_us: u64,
        max_work_us: u64,
        max_gap_ms: f32,
    }

    impl DockAnimTelemetry {
        fn new() -> Self {
            Self {
                burst_start: None,
                last_frame: None,
                frames: 0,
                total_work_us: 0,
                max_work_us: 0,
                max_gap_ms: 0.0,
            }
        }

        fn start(&mut self, now: Instant) {
            self.burst_start = Some(now);
            self.last_frame = Some(now);
            self.frames = 0;
            self.total_work_us = 0;
            self.max_work_us = 0;
            self.max_gap_ms = 0.0;
        }

        fn record(&mut self, now: Instant, work_us: u64) {
            if let Some(prev) = self.last_frame {
                let gap_ms = (now - prev).as_secs_f32() * 1000.0;
                if gap_ms > self.max_gap_ms {
                    self.max_gap_ms = gap_ms;
                }
            }
            self.last_frame = Some(now);
            self.frames += 1;
            self.total_work_us += work_us;
            self.max_work_us = self.max_work_us.max(work_us);
        }

        fn finish(&mut self, gpu_icons: bool) {
            if let Some(start) = self.burst_start.take()
                && self.frames >= 6
            {
                let elapsed = start.elapsed().as_secs_f64().max(1e-6);
                let fps = f64::from(self.frames) / elapsed;
                let avg_ms = (self.total_work_us as f64 / f64::from(self.frames)) / 1000.0;
                let max_ms = self.max_work_us as f64 / 1000.0;
                diag_log(&format!(
                    "dock_telemetry: gpu_icons={gpu_icons} frames={} fps={fps:.1} avg={avg_ms:.2}ms max={max_ms:.2}ms max_gap={:.2}ms",
                    self.frames, self.max_gap_ms
                ));
            }
            self.last_frame = None;
            self.frames = 0;
        }
    }

    enum DeferredTopBarModal {
        Item {
            monitor_idx: usize,
            item_id: TopBarItemId,
        },
        Spotlight,
        Preferences,
    }

    struct DockApp {
        shell_pid: u32,
        config_path: PathBuf,
        reserve_appbar: bool,
        replace_taskbar: bool,
        menu_bar_cfg: MenuBarConfig,
        system_lang: Language,
        system_24h: bool,
        theme: DockTheme,
        appearance: Appearance,
        os_dark: bool,
        settings_save_after: Option<Instant>,
        monitor: MonitorMetrics,
        monitors: Vec<MonitorEntry>,
        window_rect: ScreenRect,
        model: DockModel,
        ui: DockUiState,
        scene: DockRenderScene,
        top_bar: TopMenuBarHost,
        active_app: ActiveAppInfo,
        last_active_hwnd: Option<WindowId>,
        last_windows: Vec<WindowInfo>,
        battery: BatteryStatus,
        network: NetworkStatus,
        status_worker: SystemStatusWorker,
        window_settle: WindowTopSettleAnimator,
        drag_started_at: Option<Instant>,
        pending_modal: Option<DeferredTopBarModal>,
        spotlight_hotkey: Option<SpotlightHotkeyGuard>,
        tracker: Win32WindowTracker,
        icon_targets: DockIconTargets,
        window_animator: WindowAnimator,
        icons: Win32IconProvider,
        icon_keys: Vec<String>,
        icon_key_hashes: Vec<u64>,
        /// Icons of apps that just closed, kept (by app id) while they shrink out of the row.
        leaving_icons: HashMap<String, (u64, IconBitmap, u64)>,
        menu_app_id: Option<String>,
        is_hovering: bool,
        is_animating: bool,
        hit_region_mode: HitRegionMode,
        anim_telemetry: DockAnimTelemetry,
        // Drop order matters: 1) unhook WinEvent callbacks, 2) stop/join AsyncWindowTracker,
        // 3) restore Windows taskbar synchronously so no worker can re-hide it during exit.
        win_hooks: Option<WinEventHookGuard>,
        window_sync: Option<AsyncWindowTracker>,
        appbar: Win32AppBarHost,
        taskbar: TaskbarReplacementGuard,
        menu_styler: Win32MenuStylerGuard,
        ipc_rx: Receiver<FinderMessage>,
        sentinel: SentinelGuard,
        last_tick: Instant,
        started_at: Instant,
        smoke_test_ms: Option<u64>,
        hit_mask: Vec<u32>,
        frame_buf: Vec<u32>,
    }

    impl DockApp {
        fn is_finder(item: &shell_core::DockItem) -> bool {
            item.app_id.eq_ignore_ascii_case("mako-finder")
                || item.exec.eq_ignore_ascii_case("mako-finder.exe")
        }

        fn compute_window_rect(
            monitor: MonitorMetrics,
            canvas_w: u32,
            canvas_h: u32,
            theme: &DockTheme,
            replace_taskbar: bool,
        ) -> ScreenRect {
            // When replacing the Windows taskbar, sit flush at the real bottom of the screen!
            let anchor = if replace_taskbar {
                monitor.screen_rect
            } else {
                monitor.work_area
            };
            let w = (canvas_w as i32).min(anchor.width.max(220));
            let h = canvas_h as i32;
            let x = anchor.x + (anchor.width - w) / 2;
            let y =
                anchor.bottom() - h + DOCK_SHADOW_PAD_BOTTOM as i32 - theme.bottom_margin as i32;
            ScreenRect::new(x, y.max(anchor.y), w, h)
        }

        /// Room for this many more icons (and the separator) is kept in the Dock window, so
        /// apps opening and closing animate inside it instead of resizing and re-centring the
        /// window mid-animation (which shows as a one-frame jump of the whole Dock).
        const CANVAS_HEADROOM_ITEMS: usize = 4;

        fn refresh_geometry_and_buffers(&mut self) {
            let (cw, ch) = DockUiState::required_canvas_size(
                self.model.items().len() + Self::CANVAS_HEADROOM_ITEMS,
                true,
                &self.theme,
                self.monitor.screen_rect.width.max(220) as u32,
            );
            self.apply_canvas(cw, ch);
        }

        /// After apps open or close: keep the window as it is while the row still fits, and
        /// only grow it (with fresh headroom) when it no longer does.
        fn refresh_geometry_for_item_change(&mut self) {
            let (need_w, need_h) = DockUiState::required_canvas_size(
                self.model.items().len(),
                self.model.has_separator(),
                &self.theme,
                self.monitor.screen_rect.width.max(220) as u32,
            );
            let current = self.window_rect;
            let fits = need_h as i32 == current.height
                && (need_w as i32 <= current.width
                    || current.width >= self.monitor.screen_rect.width);
            if fits {
                self.hit_region_mode = HitRegionMode::Unset;
            } else {
                self.refresh_geometry_and_buffers();
            }
        }

        fn apply_canvas(&mut self, cw: u32, ch: u32) {
            self.window_rect =
                Self::compute_window_rect(self.monitor, cw, ch, &self.theme, self.replace_taskbar);
            self.hit_region_mode = HitRegionMode::Unset;
            if !self.frame_buf.is_empty() {
                let pixels = (self.window_rect.width as usize) * (self.window_rect.height as usize);
                self.hit_mask.resize(pixels, 0);
                self.frame_buf.resize(pixels, 0);
            }
        }

        fn ensure_all_icons(&mut self, async_load: bool) {
            self.icon_keys.clear();
            self.icon_key_hashes.clear();
            let desired_icon_px = (self.theme.base_icon_size * self.monitor.dpi_scale * 1.75)
                .round()
                .clamp(64.0, 128.0) as u32;
            for item in self.model.items() {
                let key = if async_load {
                    self.icons.ensure_icon_async(
                        &item.app_id,
                        &item.exec,
                        item.primary_window(),
                        desired_icon_px,
                    )
                } else {
                    self.icons.ensure_icon(
                        &item.app_id,
                        &item.exec,
                        item.primary_window(),
                        desired_icon_px,
                    )
                };
                self.icon_key_hashes.push(hash_icon_key(&key));
                self.icon_keys.push(key);
            }
            self.icons.retain_keys(&self.icon_keys);
        }

        fn resolved_lang(&self) -> Language {
            self.menu_bar_cfg.language.resolve(self.system_lang)
        }

        fn resolved_24h(&self) -> bool {
            self.menu_bar_cfg.clock_24h.unwrap_or(self.system_24h)
        }

        fn apply_window_snapshot(&mut self, windows: &[WindowInfo]) -> bool {
            let next_active = resolve_active_app(windows, self.last_active_hwnd, self.shell_pid);
            if let Some(h) = next_active.hwnd {
                self.last_active_hwnd = Some(h);
            }
            let active_changed = next_active != self.active_app;
            self.active_app = next_active;
            self.last_windows = windows.to_vec();

            let before: Vec<(String, usize)> = self
                .model
                .items()
                .iter()
                .enumerate()
                .map(|(i, item)| (item.app_id.clone(), i))
                .collect();
            let changed = self.model.sync_windows(windows, self.shell_pid);
            if changed {
                // Keep the icon of every app that just left, so it can shrink out of the row
                // after the icon cache lets it go.
                for (app_id, i) in before {
                    if self.model.items().iter().any(|item| item.app_id == app_id) {
                        continue;
                    }
                    if let (Some(key), Some(&hash)) =
                        (self.icon_keys.get(i), self.icon_key_hashes.get(i))
                        && let Some((bitmap, generation)) = self.icons.get_cached_with_gen(key)
                    {
                        self.leaving_icons
                            .insert(app_id, (hash, bitmap.clone(), generation));
                    }
                }
                self.ensure_all_icons(true);
                self.refresh_geometry_for_item_change();
                self.ui.update_targets(
                    self.model.items(),
                    self.model.pinned_count(),
                    self.model.has_separator(),
                    &self.theme,
                    (
                        self.window_rect.width as u32,
                        self.window_rect.height as u32,
                    ),
                );
            }
            if active_changed && !self.top_bar.is_empty() {
                self.top_bar.relayout_all(
                    self.resolved_lang(),
                    &self.active_app,
                    self.battery,
                    &self.menu_bar_cfg,
                );
                self.top_bar
                    .present_all(&self.theme, self.battery, &self.network);
            }
            changed
        }

        fn update_top_bar_window_context(&mut self, window: &mut LayeredDockWindow) {
            if self.top_bar.is_empty() {
                return;
            }
            let bar_monitors: Vec<MonitorEntry> =
                self.top_bar.bars.iter().map(|b| b.monitor).collect();
            let contexts =
                probe_monitors_window_context(&bar_monitors, MENU_BAR_HEIGHT_DIP, self.shell_pid);
            let mut needs_anim = false;
            for (bar, ctx) in self.top_bar.bars.iter_mut().zip(contexts) {
                bar.update_window_context(
                    ctx,
                    self.menu_bar_cfg.auto_hide_fullscreen,
                    self.pending_modal.is_some(),
                );
                bar.ui.set_focus_state(
                    bar.ui.hovered,
                    bar.ui.active,
                    ctx.has_focused_window,
                    &bar.layout,
                );
                if bar.ui.is_animating() {
                    needs_anim = true;
                }
            }
            if needs_anim {
                self.wake_animation(window);
            }
        }

        fn is_dragging_window(&mut self) -> bool {
            if let Some(started) = self.drag_started_at {
                // Safety auto-expiry in case a dragged app crashes before sending MOVESIZEEND.
                if started.elapsed() >= Duration::from_secs(15) {
                    self.drag_started_at = None;
                    return false;
                }
                true
            } else {
                false
            }
        }

        fn rebuild_top_bars(&mut self, window: &mut LayeredDockWindow) {
            self.monitors = all_monitors_metrics();
            self.window_settle.cancel_all();
            let cap = window.capture_source();
            // Clear existing bars (releasing any old `ABE_TOP` AppBars) BEFORE adjusting work area
            // so `replace_taskbar = true` (`SPI_SETWORKAREA`) and `replace_taskbar = false`
            // (`ABE_TOP` AppBar) NEVER overlap or fight Explorer!
            self.top_bar.destroy_all();
            self.taskbar.apply_desktop_work_areas(
                &self.monitors,
                self.replace_taskbar,
                self.menu_bar_cfg.enabled,
                self.menu_bar_cfg.multi_monitor,
                MENU_BAR_HEIGHT_DIP,
            );
            // Silent `SPI_SETWORKAREA` (`flags = 0`, zero broadcast) manages `rcWork` cleanly in
            // BOTH modes without registering a Win32 AppBar that fights Windows 11 Explorer!
            self.top_bar.rebuild_monitors(
                &self.monitors,
                &self.menu_bar_cfg,
                window.hwnd(),
                window.dcomp_ctx(),
                cap.as_ref(),
                false,
            );
            self.monitor = primary_monitor_metrics();
            window.set_menubar_status_timer(self.menu_bar_cfg.enabled);
            if self.menu_bar_cfg.enabled {
                let (_, next_ms) = self
                    .top_bar
                    .update_clock(self.resolved_lang(), self.resolved_24h());
                window.schedule_clock_timer(next_ms);
                self.top_bar.relayout_all(
                    self.resolved_lang(),
                    &self.active_app,
                    self.battery,
                    &self.menu_bar_cfg,
                );
                self.update_top_bar_window_context(window);
                self.top_bar
                    .present_all(&self.theme, self.battery, &self.network);
            }
            if self.menu_bar_cfg.search_hotkey_enabled && self.spotlight_hotkey.is_none() {
                self.spotlight_hotkey = SpotlightHotkeyGuard::register(window.hwnd()).ok();
            } else if !self.menu_bar_cfg.search_hotkey_enabled {
                self.spotlight_hotkey = None;
            }
        }

        fn open_finder_at(&self, path: PathBuf) {
            let ipc_mode = if self.theme.mode.is_dark() {
                IpcThemeMode::Dark
            } else {
                IpcThemeMode::Light
            };
            if send_dock_message(
                &default_pipe_name(),
                &DockMessage::OpenAt { path: path.clone() },
            )
            .is_ok()
            {
                let _ = send_dock_message(
                    &default_pipe_name(),
                    &DockMessage::ThemeChanged { mode: ipc_mode },
                );
                return;
            }
            let resolved = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.join("mako-finder.exe")))
                .filter(|p| p.exists())
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| "mako-finder.exe".to_string());
            let args = vec![
                if self.theme.mode.is_dark() {
                    "--dark".to_string()
                } else {
                    "--light".to_string()
                },
                path.to_string_lossy().into_owned(),
            ];
            let _ = self.tracker.launch(&resolved, &args);
        }

        fn apply_top_bar_effect(&mut self, effect: TopBarEffect, window: &mut LayeredDockWindow) {
            match effect {
                TopBarEffect::None => {}
                TopBarEffect::SetTheme(next_mode) => {
                    let mut appearance = self.appearance;
                    appearance.glass.style = GlassMode::fixed(next_mode);
                    self.apply_appearance(appearance, window);
                    spawn_notify_settings(appearance);
                }
                TopBarEffect::ApplyPreferences(draft) => {
                    let bar_changed = draft.menu_bar.enabled != self.menu_bar_cfg.enabled
                        || draft.menu_bar.multi_monitor != self.menu_bar_cfg.multi_monitor;
                    let taskbar_changed = draft.replace_taskbar != self.replace_taskbar;
                    self.menu_bar_cfg = draft.menu_bar;
                    self.replace_taskbar = draft.replace_taskbar;
                    let _ = set_autostart_enabled(draft.autostart);
                    if draft.theme_mode != self.theme.mode {
                        let mut appearance = self.appearance;
                        appearance.glass.style = GlassMode::fixed(draft.theme_mode);
                        self.apply_appearance(appearance, window);
                        spawn_notify_settings(appearance);
                    }
                    if bar_changed || taskbar_changed {
                        self.rebuild_top_bars(window);
                        self.refresh_geometry_and_buffers();
                        self.render_and_present(window);
                    } else if self.menu_bar_cfg.enabled {
                        let (_, next_ms) = self
                            .top_bar
                            .update_clock(self.resolved_lang(), self.resolved_24h());
                        window.schedule_clock_timer(next_ms);
                        self.top_bar.relayout_all(
                            self.resolved_lang(),
                            &self.active_app,
                            self.battery,
                            &self.menu_bar_cfg,
                        );
                        self.top_bar
                            .present_all(&self.theme, self.battery, &self.network);
                    }
                    self.save_config();
                }
                TopBarEffect::OpenFinderAt(path) => {
                    self.open_finder_at(path);
                }
                TopBarEffect::LaunchTarget(target) => {
                    if target.eq_ignore_ascii_case("mako-finder.exe") {
                        let home = std::env::var_os("USERPROFILE")
                            .map(PathBuf::from)
                            .unwrap_or_else(|| PathBuf::from(r"C:\"));
                        self.open_finder_at(home);
                    } else {
                        open_shell_target(&target);
                    }
                }
                TopBarEffect::QuitMako => {
                    self.shutdown_before_exit(window);
                }
            }
        }

        fn shutdown_before_exit(&mut self, window: &LayeredDockWindow) {
            if self.settings_save_after.is_some() {
                self.save_config();
            }
            self.window_settle.cancel_all();
            self.top_bar.destroy_all();
            self.window_animator.shutdown();
            self.win_hooks = None;
            self.window_sync = None;
            self.taskbar.restore();
            shutdown_recovery_watchdog();
            window.request_quit();
        }

        fn icon_screen_rect(&self, idx: usize) -> ScreenRect {
            // By item, not by position: while an icon shrinks out of the row the scene holds an
            // extra slot for it, so scene positions and model indices disagree.
            if let Some(slot) = self
                .scene
                .icons
                .iter()
                .find(|slot| slot.item_index == idx && slot.leaving.is_none())
            {
                ScreenRect::new(
                    self.window_rect.x + slot.rect.x.round() as i32,
                    self.window_rect.y + slot.rect.y.round() as i32,
                    slot.rect.width.round().max(1.0) as i32,
                    slot.rect.height.round().max(1.0) as i32,
                )
            } else {
                let pill = self.scene.pill_rect;
                let size = self.theme.base_icon_size.round().max(32.0) as i32;
                ScreenRect::new(
                    self.window_rect.x + pill.center_x().round() as i32 - size / 2,
                    self.window_rect.y + pill.center_y().round() as i32 - size / 2,
                    size,
                    size,
                )
            }
        }

        fn sync_icon_targets(&self) {
            let mut by_window = HashMap::with_capacity(self.model.items().len() * 2);
            let mut by_app = HashMap::with_capacity(self.model.items().len());
            for (idx, item) in self.model.items().iter().enumerate() {
                let rect = self.icon_screen_rect(idx);
                by_app.insert(item.app_id.to_ascii_lowercase(), rect);
                for &win_id in &item.windows {
                    by_window.insert(win_id, rect);
                }
            }
            let pill = self.scene.pill_rect;
            let size = self.theme.base_icon_size.round().max(32.0) as i32;
            let pill_center = ScreenRect::new(
                self.window_rect.x + pill.center_x().round() as i32 - size / 2,
                self.window_rect.y + pill.center_y().round() as i32 - size / 2,
                size,
                size,
            );
            self.icon_targets.update(by_window, by_app, pill_center);
        }

        fn install_gpu_hit_region(&mut self, window: &mut LayeredDockWindow, force_tight: bool) {
            let pill = self.scene.pill_rect;
            let pill_arr = [pill.x, pill.y, pill.width, pill.height];
            if !force_tight && self.is_animating {
                if self.hit_region_mode == HitRegionMode::HoverEnvelope {
                    return;
                }
                if self.is_hovering {
                    let extra_top =
                        (self.theme.base_icon_size * (self.theme.max_magnification - 1.0) + 18.0)
                            .ceil();
                    let cw = self.window_rect.width as f32;
                    let env_x = (pill.x - 48.0).max(4.0);
                    let env_r = (pill.right() + 48.0).min((cw - 4.0).max(env_x + 16.0));
                    let env_y = (pill.y - extra_top).max(0.0);
                    let env = [
                        env_x,
                        env_y,
                        env_r - env_x,
                        (pill.bottom() - env_y).max(16.0),
                    ];
                    window.set_interactive_shapes(pill_arr, self.scene.pill_corner_radius, &[env]);
                    self.hit_region_mode = HitRegionMode::HoverEnvelope;
                }
                return;
            }
            let extra_rects: Vec<[f32; 4]> = self
                .scene
                .icons
                .iter()
                .map(|slot| [slot.rect.x, slot.rect.y, slot.rect.width, slot.rect.height])
                .collect();
            window.set_interactive_shapes(pill_arr, self.scene.pill_corner_radius, &extra_rects);
            self.hit_region_mode = HitRegionMode::Tight;
        }

        fn render_and_present(&mut self, window: &mut LayeredDockWindow) {
            let cw = self.window_rect.width as u32;
            let ch = self.window_rect.height as u32;
            self.ui.update_scene(
                &mut self.scene,
                self.model.items(),
                self.model.pinned_count(),
                self.model.has_separator(),
                &self.theme,
                (cw, ch),
            );

            if self.icon_keys.len() != self.model.items().len() {
                self.ensure_all_icons(true);
            }
            if !self.leaving_icons.is_empty() {
                let scene = &self.scene;
                self.leaving_icons.retain(|app_id, _| {
                    scene
                        .icons
                        .iter()
                        .any(|slot| slot.leaving.as_deref() == Some(app_id))
                });
            }

            let pill = self.scene.pill_rect;
            if window.has_gpu_glass() {
                let gpu_icons: Vec<GpuDockIcon<'_>> = self
                    .scene
                    .icons
                    .iter()
                    .map(|slot| {
                        let i = slot.item_index;
                        let (key, bitmap, generation) = match slot.leaving.as_deref() {
                            Some(app_id) => self
                                .leaving_icons
                                .get(app_id)
                                .map_or((u64::MAX, None, 0), |(hash, bmp, g)| {
                                    (*hash, Some(bmp), *g)
                                }),
                            None => {
                                let key = self.icon_key_hashes.get(i).copied().unwrap_or(i as u64);
                                let (bitmap, generation) = self
                                    .icon_keys
                                    .get(i)
                                    .and_then(|k| self.icons.get_cached_with_gen(k))
                                    .map_or((None, 0), |(bmp, g)| (Some(bmp), g));
                                (key, bitmap, generation)
                            }
                        };
                        let dot = slot.is_running.then(|| {
                            let argb = if slot.is_focused {
                                self.theme.dot_active_argb
                            } else {
                                self.theme.dot_running_argb
                            };
                            (
                                [slot.dot_center.0, slot.dot_center.1],
                                self.theme.dot_radius,
                                argb,
                            )
                        });
                        GpuDockIcon {
                            key,
                            generation,
                            bitmap,
                            rect: [slot.rect.x, slot.rect.y, slot.rect.width, slot.rect.height],
                            dot,
                        }
                    })
                    .collect();
                let overlay = GpuDockOverlay {
                    icons: &gpu_icons,
                    separator: self
                        .scene
                        .separator
                        .map(|(sx, y0, y1)| ([sx, y0, y1], self.theme.separator_argb)),
                };
                if let Err(err) = window.present_gpu_scene(
                    self.window_rect,
                    [pill.x, pill.y, pill.width, pill.height],
                    self.scene.pill_corner_radius,
                    &self.theme,
                    &overlay,
                ) {
                    diag_log(&format!("present failed: {err}"));
                }
                self.install_gpu_hit_region(window, false);
                if !self.is_hovering && !self.is_animating {
                    self.sync_icon_targets();
                }
                return;
            }

            // CPU flat-glass fallback when D3D11 GPU glass is unavailable.
            let pixels = (cw as usize) * (ch as usize);
            if self.hit_mask.len() != pixels {
                self.hit_mask.resize(pixels, 0);
                self.frame_buf.resize(pixels, 0);
            }
            TidalGlassDockRenderer::render_gpu_layers(
                &self.scene,
                &self.theme,
                self.scene
                    .icons
                    .iter()
                    .map(|slot| match slot.leaving.as_deref() {
                        Some(app_id) => self.leaving_icons.get(app_id).map(|(_, bmp, _)| bmp),
                        None => self
                            .icon_keys
                            .get(slot.item_index)
                            .and_then(|key| self.icons.get_cached(key)),
                    }),
                &mut self.hit_mask,
                &mut self.frame_buf,
            );
            TidalGlassDockRenderer::apply_flat_glass(
                &self.theme,
                &self.hit_mask,
                &mut self.frame_buf,
            );
            if let Err(err) =
                window.present_flat_scene(self.window_rect, &self.hit_mask, &self.frame_buf)
            {
                diag_log(&format!("present failed: {err}"));
            }
            // Keep the zero-draw DirectComposition input target strictly over the Dock pill
            // (expanding upward only while hovering so headroom stays 100% click-through!).
            let extra_top = if self.is_hovering {
                (self.theme.base_icon_size * (self.theme.max_magnification - 1.0) + 18.0).ceil()
                    as i32
            } else {
                4
            };
            let hit_x = self.window_rect.x + self.scene.pill_rect.x.floor() as i32 - 6;
            let hit_y = (self.window_rect.y + self.scene.pill_rect.y.floor() as i32 - extra_top)
                .max(self.window_rect.y);
            let hit_w = self.scene.pill_rect.width.ceil() as i32 + 12;
            let hit_bottom = self.window_rect.y + self.scene.pill_rect.bottom().ceil() as i32 + 8;
            window.set_interactive_rect(ScreenRect::new(
                hit_x,
                hit_y,
                hit_w.max(16),
                (hit_bottom - hit_y).max(16),
            ));
            if !self.is_hovering && !self.is_animating {
                self.sync_icon_targets();
            }
        }

        fn wake_animation(&mut self, window: &mut LayeredDockWindow) {
            if !self.is_animating {
                let now = Instant::now();
                self.last_tick = now;
                self.is_animating = true;
                self.anim_telemetry.start(now);
                window.set_animating(true);
            }
        }

        fn write_config(&self) -> bool {
            let mode = self.appearance.glass_mode(self.os_dark);
            let mut cfg = self.model.to_config(
                mode,
                self.theme.base_icon_size,
                self.theme.max_magnification,
                self.reserve_appbar,
                self.replace_taskbar,
            );
            cfg.menu_bar = self.menu_bar_cfg.clone();
            cfg.set_appearance(self.appearance, mode);
            if let Err(err) = cfg.save(&self.config_path) {
                diag_log(&format!("saving dock config failed: {err}"));
                return false;
            }
            true
        }

        fn save_config(&self) {
            self.write_config();
        }

        fn apply_appearance(&mut self, appearance: Appearance, window: &mut LayeredDockWindow) {
            let now_dark = appearance.interface.dark(self.os_dark);
            let next_mode = appearance.glass_mode(self.os_dark);
            let previous_mode = self.theme.mode;
            if self.appearance != appearance {
                self.appearance = appearance;
                self.window_animator.apply_settings(appearance.animations);
                self.settings_save_after = Some(Instant::now() + Duration::from_millis(180));
            }
            let theme = DockTheme::from_mode(next_mode)
                .with_overrides(self.theme.base_icon_size, self.theme.max_magnification)
                .with_appearance(appearance, self.os_dark);
            self.menu_styler.set_dark_mode(now_dark);
            if self.theme != theme {
                self.theme = theme;
                window.set_context_menu_theme(&self.theme);
                self.render_and_present(window);
                if !self.top_bar.is_empty() {
                    self.top_bar
                        .present_all(&self.theme, self.battery, &self.network);
                }
            }

            if previous_mode.is_dark() != next_mode.is_dark() {
                let ipc_mode = if self.theme.mode.is_dark() {
                    IpcThemeMode::Dark
                } else {
                    IpcThemeMode::Light
                };
                let _ = std::thread::Builder::new()
                    .name("mako-dock-ipc-tx".to_string())
                    .spawn(move || {
                        let _ = send_dock_message(
                            &default_pipe_name(),
                            &DockMessage::ThemeChanged { mode: ipc_mode },
                        );
                    });
            }
        }

        fn apply_appbar_if_enabled(&mut self) {
            if self.reserve_appbar {
                let pill_h = (self.theme.base_icon_size + self.theme.pill_padding_y * 2.0 + 18.0)
                    .ceil() as i32;
                let _ = self.appbar.reserve_bottom(pill_h, self.monitor);
                self.monitor = primary_monitor_metrics();
            }
        }
    }

    impl DockWindowHandler for DockApp {
        fn hit_test_interactive(&self, local_x: f32, local_y: f32) -> bool {
            !matches!(
                DockUiState::hit_test(&self.scene, local_x, local_y),
                HitResult::None
            )
        }

        fn activates_on_press(&self, local_x: f32, local_y: f32) -> bool {
            let HitResult::Item(idx) = DockUiState::hit_test(&self.scene, local_x, local_y) else {
                return false;
            };
            let Some(item) = self.model.items().get(idx) else {
                return false;
            };
            // A click on the app that is already active minimizes it: the Dock must not take
            // the foreground first. Every other icon launches or focuses an app.
            !item
                .primary_window()
                .is_some_and(|window| !Self::is_finder(item) && is_active_window(window))
        }

        fn click_target(&self, local_x: f32, local_y: f32) -> Option<u64> {
            match DockUiState::hit_test(&self.scene, local_x, local_y) {
                HitResult::Item(idx) => {
                    Some(self.icon_key_hashes.get(idx).copied().unwrap_or(idx as u64))
                }
                _ => None,
            }
        }

        fn on_event(&mut self, window: &mut LayeredDockWindow, event: DockWindowEvent) {
            self.sentinel.beat();

            match event {
                DockWindowEvent::HeartbeatTick => {
                    if self
                        .settings_save_after
                        .is_some_and(|at| Instant::now() >= at)
                    {
                        self.settings_save_after = if self.write_config() {
                            None
                        } else {
                            Some(Instant::now() + Duration::from_secs(2))
                        };
                    }
                    if let Some(ms) = self.smoke_test_ms
                        && self.started_at.elapsed() >= Duration::from_millis(ms)
                    {
                        self.top_bar.destroy_all();
                        self.taskbar.restore();
                        window.request_quit();
                    } else if self.top_bar.any_fullscreen_active() {
                        self.update_top_bar_window_context(window);
                    }
                }
                DockWindowEvent::MouseMove(lx, ly) => {
                    // Coalesce high-frequency mouse moves (125–1000 Hz) into DwmFlush VSync ticks
                    // instead of choking the message queue, EXCEPT render Frame #1 immediately on
                    // idle wake so the very first hover frame has 0 ms startup latency!
                    self.is_hovering = true;
                    self.ui.set_hover(Some((lx, ly)));
                    self.ui.update_targets(
                        self.model.items(),
                        self.model.pinned_count(),
                        self.model.has_separator(),
                        &self.theme,
                        (
                            self.window_rect.width as u32,
                            self.window_rect.height as u32,
                        ),
                    );
                    if self.ui.is_animating() {
                        let just_woke = !self.is_animating;
                        self.wake_animation(window);
                        if just_woke {
                            self.ui.step(
                                1.0 / 120.0,
                                self.model.items(),
                                self.model.pinned_count(),
                                self.model.has_separator(),
                                &self.theme,
                                (
                                    self.window_rect.width as u32,
                                    self.window_rect.height as u32,
                                ),
                            );
                            self.render_and_present(window);
                        }
                    }
                }
                DockWindowEvent::MouseLeave => {
                    self.is_hovering = false;
                    self.ui.set_hover(None);
                    self.ui.update_targets(
                        self.model.items(),
                        self.model.pinned_count(),
                        self.model.has_separator(),
                        &self.theme,
                        (
                            self.window_rect.width as u32,
                            self.window_rect.height as u32,
                        ),
                    );
                    if self.ui.is_animating() {
                        self.wake_animation(window);
                    }
                }
                DockWindowEvent::AnimationTick => {
                    let now = Instant::now();
                    let dt = (now - self.last_tick).as_secs_f32().clamp(0.001, 0.05);
                    self.last_tick = now;

                    let dock_moving = self.ui.step(
                        dt,
                        self.model.items(),
                        self.model.pinned_count(),
                        self.model.has_separator(),
                        &self.theme,
                        (
                            self.window_rect.width as u32,
                            self.window_rect.height as u32,
                        ),
                    );
                    if dock_moving || self.is_hovering {
                        self.render_and_present(window);
                    }
                    let bar_moving = self.top_bar.step_and_present(
                        dt,
                        &self.theme,
                        self.battery,
                        &self.network,
                    );
                    let settle_moving = self.window_settle.step();
                    let still_moving = dock_moving || bar_moving || settle_moving;
                    let work_us = now.elapsed().as_micros() as u64;
                    self.anim_telemetry.record(now, work_us);
                    if !still_moving {
                        self.is_animating = false;
                        window.set_animating(false);
                        // The frame just presented was still an animating one, so it skipped the
                        // genie targets: publish the settled layout now (an app that just opened
                        // or closed moved the icons).
                        if !self.is_hovering {
                            self.sync_icon_targets();
                        }
                        if window.has_gpu_glass() {
                            self.install_gpu_hit_region(window, true);
                            // Drain any unread live backdrop frame that arrived while animating so
                            // `publish_crop` can never stall with `unread == true`.
                            let _ = window.present_gpu_backdrop();
                        }
                        self.anim_telemetry.finish(window.has_gpu_glass());
                    }
                }
                DockWindowEvent::LiveFrameReady => {
                    if !self.is_animating
                        && let Err(error) = window.present_gpu_backdrop()
                    {
                        diag_log(&error.to_string());
                    }
                }
                DockWindowEvent::LeftPress(lx, ly) => {
                    // macOS: the held-down icon is drawn darker, at once, and nothing moves.
                    if let HitResult::Item(idx) = DockUiState::hit_test(&self.scene, lx, ly) {
                        self.ui.set_pressed(Some(idx));
                        self.wake_animation(window);
                        self.render_and_present(window);
                    }
                }
                DockWindowEvent::LeftRelease => {
                    self.ui.set_pressed(None);
                    self.wake_animation(window);
                }
                DockWindowEvent::LeftClick(lx, ly) => {
                    let trace = DockLaunchTrace::begin();
                    let hit = DockUiState::hit_test(&self.scene, lx, ly);
                    trace.record(format_args!(
                        "click received x={lx:.0} y={ly:.0} hit={hit:?}"
                    ));
                    if let HitResult::Item(idx) = hit {
                        let Some(item) = self.model.items().get(idx) else {
                            trace.record(format_args!("no command: icon slot no longer exists"));
                            window.focus_return().restore();
                            return;
                        };
                        trace.record(format_args!(
                            "item={:?} target={:?}",
                            item.app_id, item.exec
                        ));
                        let is_finder = Self::is_finder(item);
                        let app_id = item.app_id.clone();
                        let focus_return = window.focus_return();
                        let finder_window = item.primary_window();
                        let icon_rect = self.icon_screen_rect(idx);
                        if is_finder {
                            if finder_window.is_none() {
                                // Not running yet: bounce until its window is up.
                                self.ui.start_launch_bounce(idx);
                                self.wake_animation(window);
                            }
                            if let Some(win_id) = finder_window {
                                if self.tracker.is_window_minimized(win_id) {
                                    if self
                                        .window_animator
                                        .try_start_dock_restore(win_id, icon_rect, trace)
                                    {
                                        return;
                                    }
                                } else if is_active_window(win_id) {
                                    let tracker = self.tracker;
                                    self.window_animator.start_dock_minimize(
                                        win_id,
                                        icon_rect,
                                        Box::new(move || tracker.minimize_window_async(win_id)),
                                    );
                                    return;
                                }
                            }
                            let initial_dir = self
                                .model
                                .items()
                                .get(idx)
                                .and_then(|it| it.args.first())
                                .map(PathBuf::from)
                                .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
                                .unwrap_or_else(|| PathBuf::from(r"C:\"));
                            let ipc_mode = if self.theme.mode.is_dark() {
                                IpcThemeMode::Dark
                            } else {
                                IpcThemeMode::Light
                            };
                            let mut args = self
                                .model
                                .items()
                                .get(idx)
                                .map(|it| it.args.clone())
                                .unwrap_or_default();
                            if !args.iter().any(|a| a == "--dark" || a == "--light") {
                                args.push(if self.theme.mode.is_dark() {
                                    "--dark".to_string()
                                } else {
                                    "--light".to_string()
                                });
                            }
                            let resolved = if let Ok(cur) = std::env::current_exe()
                                && let Some(dir) = cur.parent()
                                && dir.join("mako-finder.exe").exists()
                            {
                                dir.join("mako-finder.exe").to_string_lossy().into_owned()
                            } else {
                                "mako-finder.exe".to_string()
                            };
                            spawn_open_or_launch_finder(
                                initial_dir,
                                ipc_mode,
                                resolved,
                                args,
                                trace,
                                finder_window,
                                focus_return,
                            );
                            return;
                        }
                        if let Some(cmd) = self.model.click_action(idx) {
                            match cmd {
                                DockCommand::LaunchApp { exec, args } => {
                                    self.ui.start_launch_bounce(idx);
                                    self.wake_animation(window);
                                    spawn_launch_app(exec, args, trace, focus_return);
                                }
                                DockCommand::FocusOrToggleWindow(win_id) => {
                                    let minimized = self.tracker.is_window_minimized(win_id);
                                    let active = !minimized && is_active_window(win_id);
                                    shell_diag(&format!(
                                        "dock click: app={app_id} win={:#x} minimized={minimized} active={active}",
                                        win_id.0
                                    ));
                                    // Genie: a minimized app pours back out of its icon, and
                                    // the active app is sucked into it; otherwise plain focus.
                                    if minimized {
                                        if !self
                                            .window_animator
                                            .try_start_dock_restore(win_id, icon_rect, trace)
                                        {
                                            self.tracker.focus_from_dock(win_id, trace);
                                        }
                                    } else if active {
                                        let tracker = self.tracker;
                                        self.window_animator.start_dock_minimize(
                                            win_id,
                                            icon_rect,
                                            Box::new(move || tracker.minimize_window_async(win_id)),
                                        );
                                    } else if !self
                                        .window_animator
                                        .try_start_dock_activate(win_id, trace)
                                    {
                                        self.tracker.focus_from_dock(win_id, trace);
                                    }
                                }
                                DockCommand::CloseWindow(win_id) => {
                                    let tracker = self.tracker;
                                    self.window_animator.notify_dock_close(
                                        win_id,
                                        Box::new(move || {
                                            let _ = tracker.close_window(win_id);
                                        }),
                                    );
                                }
                                DockCommand::PinChanged => self.save_config(),
                                DockCommand::ExitShell => self.shutdown_before_exit(window),
                            }
                        } else {
                            trace.record(format_args!(
                                "no command: item has no HWND or launch target"
                            ));
                            focus_return.restore();
                        }
                    } else {
                        trace.record(format_args!("no command: click did not hit an app icon"));
                    }
                }
                DockWindowEvent::RightClick {
                    local_x,
                    local_y,
                    screen_x,
                    screen_y: _,
                } => {
                    let hit_idx = match DockUiState::hit_test(&self.scene, local_x, local_y) {
                        HitResult::Item(idx) => Some(idx),
                        _ => None,
                    };
                    let item_state = hit_idx
                        .and_then(|i| self.model.items().get(i))
                        .map(|it| (it.pinned, it.is_running()));

                    // Anchor strictly at a FIXED constant height above the Dock pill's resting top
                    // (never jumping higher when an icon is zoomed!), and smoothly relax Dock hover
                    // just like macOS so magnified icons settle cleanly out of the way.
                    let anchor_x = if let Some(idx) = hit_idx
                        && let Some(slot) = self.scene.icons.iter().find(|s| s.item_index == idx)
                    {
                        self.window_rect.x + slot.rect.center_x().round() as i32
                    } else {
                        screen_x
                    };
                    let anchor_top_y = self.window_rect.y + self.scene.pill_rect.y.floor() as i32;

                    self.is_hovering = false;
                    self.ui.set_hover(None);
                    self.ui.dismiss_tooltip_immediately();
                    if self.scene.tooltip.is_some() {
                        self.render_and_present(window);
                    }
                    self.ui.update_targets(
                        self.model.items(),
                        self.model.pinned_count(),
                        self.model.has_separator(),
                        &self.theme,
                        (
                            self.window_rect.width as u32,
                            self.window_rect.height as u32,
                        ),
                    );
                    if self.ui.is_animating() {
                        self.wake_animation(window);
                    }

                    let menu_state = ContextMenuState {
                        item_state,
                        replace_taskbar: self.replace_taskbar,
                        autostart_enabled: is_autostart_enabled(),
                        menu_bar_enabled: self.menu_bar_cfg.enabled,
                        lang: self.resolved_lang(),
                    };

                    if window.queue_context_menu(
                        anchor_x,
                        anchor_top_y,
                        self.monitor.screen_rect,
                        &self.theme,
                        self.monitor.dpi_scale,
                        menu_state,
                    ) {
                        self.menu_app_id = hit_idx
                            .and_then(|i| self.model.items().get(i))
                            .map(|item| item.app_id.clone());
                    }
                }
                DockWindowEvent::ContextMenuSelected(action) => {
                    let hit_idx = self.menu_app_id.take().and_then(|id| {
                        self.model.items().iter().position(|item| item.app_id == id)
                    });
                    match action {
                        ContextMenuAction::PinItem => {
                            if let Some(idx) = hit_idx
                                && self.model.pin_item(idx)
                            {
                                self.save_config();
                                self.ensure_all_icons(true);
                                self.refresh_geometry_and_buffers();
                                self.render_and_present(window);
                            }
                        }
                        ContextMenuAction::UnpinItem => {
                            if let Some(idx) = hit_idx
                                && self.model.unpin_item(idx)
                            {
                                self.save_config();
                                self.ensure_all_icons(true);
                                self.refresh_geometry_and_buffers();
                                self.render_and_present(window);
                            }
                        }
                        ContextMenuAction::CloseWindow => {
                            if let Some(idx) = hit_idx
                                && let Some(win_id) =
                                    self.model.items().get(idx).and_then(|i| i.primary_window())
                            {
                                let tracker = self.tracker;
                                self.window_animator.notify_dock_close(
                                    win_id,
                                    Box::new(move || {
                                        let _ = tracker.close_window(win_id);
                                    }),
                                );
                            }
                        }
                        ContextMenuAction::OpenPreferences => {
                            if window.queue_top_bar_modal() {
                                self.pending_modal = Some(DeferredTopBarModal::Preferences);
                            }
                        }
                        ContextMenuAction::ToggleMenuBar => {
                            self.menu_bar_cfg.enabled = !self.menu_bar_cfg.enabled;
                            self.rebuild_top_bars(window);
                            self.save_config();
                            self.refresh_geometry_and_buffers();
                            self.render_and_present(window);
                        }
                        ContextMenuAction::ToggleReplaceTaskbar => {
                            self.replace_taskbar = !self.replace_taskbar;
                            self.rebuild_top_bars(window);
                            self.save_config();
                            self.refresh_geometry_and_buffers();
                            self.render_and_present(window);
                        }
                        ContextMenuAction::ToggleAutostart => {
                            let next = !is_autostart_enabled();
                            let _ = set_autostart_enabled(next);
                        }
                        ContextMenuAction::ToggleTheme => {
                            let mut appearance = self.appearance;
                            let next = match appearance.glass_mode(self.os_dark) {
                                DockThemeMode::Light => DockThemeMode::Dark,
                                DockThemeMode::Dark => DockThemeMode::Light,
                                DockThemeMode::DynamicLight => DockThemeMode::DynamicDark,
                                DockThemeMode::DynamicDark => DockThemeMode::DynamicLight,
                            };
                            appearance.glass.style = GlassMode::fixed(next);
                            self.apply_appearance(appearance, window);
                            spawn_notify_settings(appearance);
                        }
                        ContextMenuAction::OpenSettings => spawn_open_settings(),
                        ContextMenuAction::ExitShell => {
                            self.shutdown_before_exit(window);
                        }
                    }
                }
                DockWindowEvent::WindowsReady => {
                    let dragging = self.is_dragging_window();
                    self.taskbar.ensure_work_areas_intact(dragging);
                    let latest = self
                        .window_sync
                        .as_ref()
                        .and_then(AsyncWindowTracker::take_latest);
                    if let Some(windows) = latest
                        && self.apply_window_snapshot(&windows)
                    {
                        if self.ui.is_animating() {
                            self.wake_animation(window);
                        }
                        self.render_and_present(window);
                    }
                    self.update_top_bar_window_context(window);
                }
                DockWindowEvent::WindowMoveSizeStart(hwnd_raw) => {
                    self.drag_started_at = Some(Instant::now());
                    self.window_settle.cancel_for(hwnd_raw);
                }
                DockWindowEvent::WindowMoveSizeEnd(hwnd_raw) => {
                    self.drag_started_at = None;
                    if !self.top_bar.is_empty() {
                        let bars: Vec<(isize, ScreenRect, ScreenRect)> = self
                            .top_bar
                            .bars
                            .iter()
                            .map(|b| (b.monitor.hmon_raw, b.monitor.metrics.screen_rect, b.rect))
                            .collect();
                        if self
                            .window_settle
                            .on_window_released(hwnd_raw, &bars, self.shell_pid)
                        {
                            self.wake_animation(window);
                        }
                    }
                    self.update_top_bar_window_context(window);
                }
                DockWindowEvent::ClockMinuteTick => {
                    if !self.top_bar.is_empty() {
                        let (changed, next_ms) = self
                            .top_bar
                            .update_clock(self.resolved_lang(), self.resolved_24h());
                        window.schedule_clock_timer(next_ms);
                        if changed {
                            self.top_bar.relayout_all(
                                self.resolved_lang(),
                                &self.active_app,
                                self.battery,
                                &self.menu_bar_cfg,
                            );
                            self.top_bar
                                .present_all(&self.theme, self.battery, &self.network);
                        }
                    }
                }
                DockWindowEvent::MenuBarStatusTick => {
                    if !self.top_bar.is_empty() {
                        // Non-blocking background refresh on MTA worker (0.001 ms on UI thread!).
                        self.status_worker.request_basic_refresh();
                    }
                }
                DockWindowEvent::SystemStatusReady => {
                    if !self.top_bar.is_empty() {
                        let snap = self.status_worker.snapshot();
                        let changed =
                            snap.battery != self.battery || snap.network.kind != self.network.kind;
                        self.battery = snap.battery;
                        self.network = snap.network;
                        if changed {
                            self.top_bar.relayout_all(
                                self.resolved_lang(),
                                &self.active_app,
                                self.battery,
                                &self.menu_bar_cfg,
                            );
                            self.top_bar
                                .present_all(&self.theme, self.battery, &self.network);
                        }
                    }
                }
                DockWindowEvent::MenuBarAppBarPosChanged { monitor_idx } => {
                    // Only active when `replace_taskbar == false`; never call `SPI_SETWORKAREA` here!
                    if !self.replace_taskbar
                        && let Some(bar) = self.top_bar.bars.get_mut(monitor_idx)
                    {
                        bar.reassert_appbar();
                    }
                }
                DockWindowEvent::MenuBarSetActive { monitor_idx, active } => {
                    let mut wake = false;
                    if let Some(bar) = self.top_bar.bars.get_mut(monitor_idx) {
                        bar.ui.set_focus_state(active, active, true, &bar.layout);
                        wake = bar.ui.is_animating();
                        bar.present(&self.theme, self.battery, &self.network);
                    }
                    if wake {
                        self.wake_animation(window);
                    }
                }
                DockWindowEvent::MenuBarMouseMove {
                    monitor_idx,
                    local_x,
                    local_y,
                } => {
                    let mut wake = false;
                    if let Some(bar) = self.top_bar.bars.get_mut(monitor_idx) {
                        let hit = bar.layout.hit_test(local_x, local_y);
                        if hit != bar.ui.hovered {
                            bar.ui.set_focus_state(hit, bar.ui.active, true, &bar.layout);
                            wake = bar.ui.is_animating();
                            bar.present(&self.theme, self.battery, &self.network);
                        }
                    }
                    if wake {
                        self.wake_animation(window);
                    }
                }
                DockWindowEvent::MenuBarMouseLeave { monitor_idx } => {
                    let mut wake = false;
                    if let Some(bar) = self.top_bar.bars.get_mut(monitor_idx)
                        && bar.ui.hovered.is_some()
                    {
                        bar.ui
                            .set_focus_state(None, bar.ui.active, bar.ui.monitor_focused, &bar.layout);
                        wake = bar.ui.is_animating();
                        bar.present(&self.theme, self.battery, &self.network);
                    }
                    if wake {
                        self.wake_animation(window);
                    }
                }
                DockWindowEvent::MenuBarClick {
                    monitor_idx,
                    local_x,
                    local_y,
                } => {
                    if let Some(bar) = self.top_bar.bars.get(monitor_idx)
                        && let Some(item_id) = bar.layout.hit_test(local_x, local_y)
                        && window.queue_top_bar_modal()
                    {
                        self.pending_modal = Some(DeferredTopBarModal::Item {
                            monitor_idx,
                            item_id,
                        });
                    }
                }
                DockWindowEvent::MenuBarLiveFrame { monitor_idx } => {
                    let mut wake = false;
                    if let Some(bar) = self.top_bar.bars.get_mut(monitor_idx)
                        && bar.on_live_frame()
                    {
                        wake = bar.ui.is_animating();
                        bar.present(&self.theme, self.battery, &self.network);
                    }
                    if wake {
                        self.wake_animation(window);
                    }
                }
                DockWindowEvent::SpotlightHotkey => {
                    if window.queue_top_bar_modal() {
                        self.pending_modal = Some(DeferredTopBarModal::Spotlight);
                    }
                }
                DockWindowEvent::IconsReady => {
                    if self.icons.drain_ready(&self.icon_keys) {
                        self.render_and_present(window);
                    }
                }
                DockWindowEvent::IpcWake => {
                    // Only the newest live edit from Settings matters; Finder's other messages
                    // never touch the Dock's Liquid Glass theme.
                    let mut preview = None;
                    while let Ok(message) = self.ipc_rx.try_recv() {
                        if let FinderMessage::AppearancePreview { appearance } = message {
                            preview = Some(appearance);
                        }
                    }
                    if let Some(mut appearance) = preview {
                        appearance.glass = appearance.glass.sanitize();
                        self.apply_appearance(appearance, window);
                    }
                }
                DockWindowEvent::DisplayOrWallpaperChanged => {
                    window.refresh_live_capture();
                    let next_mon = primary_monitor_metrics();
                    let screen_or_dpi_changed = next_mon.screen_rect != self.monitor.screen_rect
                        || (next_mon.dpi_scale - self.monitor.dpi_scale).abs() > 1e-3;
                    let work_area_changed = next_mon.work_area != self.monitor.work_area;
                    self.monitor = next_mon;
                    if screen_or_dpi_changed {
                        self.apply_appbar_if_enabled();
                        self.rebuild_top_bars(window);
                    }
                    if screen_or_dpi_changed || work_area_changed {
                        self.refresh_geometry_and_buffers();
                        self.render_and_present(window);
                    }
                }
                DockWindowEvent::SystemThemeChanged => {
                    let dark = windows_apps_use_dark_theme();
                    if dark != self.os_dark {
                        self.os_dark = dark;
                        self.apply_appearance(self.appearance, window);
                    }
                }
                DockWindowEvent::EmergencyExitHotkey | DockWindowEvent::CloseRequested => {
                    self.shutdown_before_exit(window);
                }
            }
        }

        fn take_top_bar_modal(&mut self, window: &mut LayeredDockWindow) -> Option<TopBarModalJob> {
            let modal = self.pending_modal.take()?;
            let dcomp_ctx = window.dcomp_ctx().cloned();
            let capture_source = window.capture_source();
            let lang = self.resolved_lang();
            let use_24h = self.resolved_24h();
            let snap = self.status_worker.snapshot();

            match modal {
                DeferredTopBarModal::Spotlight => {
                    let primary = self.monitors.first().copied().unwrap_or(MonitorEntry {
                        metrics: self.monitor,
                        is_primary: true,
                        hmon_raw: 0,
                    });
                    self.status_worker
                        .request_spotlight_refresh(self.model.pinned().to_vec(), lang);
                    Some(TopBarModalJob::Spotlight {
                        monitor: primary,
                        theme: self.theme.clone(),
                        lang,
                        spotlight_catalog: snap.spotlight_catalog,
                        dcomp_ctx,
                        capture_source,
                    })
                }
                DeferredTopBarModal::Preferences => {
                    let primary = self.monitors.first().copied().unwrap_or(MonitorEntry {
                        metrics: self.monitor,
                        is_primary: true,
                        hmon_raw: 0,
                    });
                    Some(TopBarModalJob::Preferences {
                        monitor: primary,
                        theme: self.theme.clone(),
                        lang,
                        initial: PreferencesDraft {
                            theme_mode: self.theme.mode,
                            menu_bar: self.menu_bar_cfg.clone(),
                            replace_taskbar: self.replace_taskbar,
                            autostart: is_autostart_enabled(),
                        },
                        dcomp_ctx,
                        capture_source,
                    })
                }
                DeferredTopBarModal::Item {
                    monitor_idx,
                    item_id,
                } => {
                    let (monitor, scrub_targets) = self
                        .top_bar
                        .bars
                        .get(monitor_idx)
                        .map(|b| (b.monitor, b.scrub_targets()))?;
                    if item_id == TopBarItemId::Right(TopBarSystemItem::Search) {
                        self.status_worker
                            .request_spotlight_refresh(self.model.pinned().to_vec(), lang);
                        return Some(TopBarModalJob::Spotlight {
                            monitor,
                            theme: self.theme.clone(),
                            lang,
                            spotlight_catalog: snap.spotlight_catalog,
                            dcomp_ctx,
                            capture_source,
                        });
                    }
                    // Kick async background refreshes so subsequent panel opens are always fresh.
                    self.status_worker.request_network_scan();
                    self.status_worker
                        .request_control_center_refresh(monitor.hmon_raw, lang);
                    Some(TopBarModalJob::BarItem(Box::new(BarItemJob {
                        monitor_idx,
                        initial_item: item_id,
                        notify_hwnd_raw: window.hwnd().0 as isize,
                        monitor,
                        theme: self.theme.clone(),
                        lang,
                        use_24h,
                        gpu_active: window.has_gpu_glass(),
                        active_app: self.active_app.clone(),
                        all_windows: self.last_windows.clone(),
                        shell_pid: self.shell_pid,
                        pinned_apps: self.model.pinned().to_vec(),
                        menu_bar_cfg: self.menu_bar_cfg.clone(),
                        replace_taskbar: self.replace_taskbar,
                        autostart: is_autostart_enabled(),
                        battery: snap.battery,
                        network: snap.network,
                        control_center: snap.control_center,
                        spotlight_catalog: snap.spotlight_catalog,
                        scrub_targets,
                        dcomp_ctx,
                        capture_source,
                    })))
                }
            }
        }

        fn finish_top_bar_modal(&mut self, window: &mut LayeredDockWindow, effect: TopBarEffect) {
            self.pending_modal = None;
            self.apply_top_bar_effect(effect, window);
            self.status_worker.request_basic_refresh();
            if self.top_bar.any_animating() {
                self.wake_animation(window);
            }
        }
    }

    pub fn run() -> anyhow::Result<()> {
        // 1. Per-Monitor v2 DPI awareness before any Win32 window or monitor queries.
        enable_per_monitor_v2();

        let cli = CliOptions::parse();
        if cli.probe_dwm_visual {
            return run_probe_dwm_visual().map_err(anyhow::Error::msg);
        }

        // 2. Single-instance mutex (clean exit if already running).
        let _single_instance = match SingleInstanceGuard::acquire() {
            Ok(guard) => guard,
            Err(PortError::AlreadyRunning) => return Ok(()),
            Err(e) => return Err(e).context("failed to acquire single-instance mutex"),
        };

        let config_path = cli.config_path.unwrap_or_else(default_config_path);
        let config = DockConfig::load_or_create(&config_path)
            .with_context(|| format!("failed to load dock config at {}", config_path.display()))?;

        let os_dark = windows_apps_use_dark_theme();
        let mut appearance = config.appearance();
        if let Some(mode) = cli.theme_override {
            appearance.glass.style = GlassMode::fixed(mode);
        }
        let theme_mode = appearance.glass_mode(os_dark);
        let theme = DockTheme::from_mode(theme_mode)
            .with_overrides(config.icon_size, config.max_magnification)
            .with_appearance(appearance, os_dark);
        let reserve_appbar = cli.reserve_appbar || config.reserve_appbar;
        let replace_taskbar = cli
            .replace_taskbar_override
            .unwrap_or(config.replace_taskbar);

        let menu_bar_cfg = config.menu_bar.clone();
        let system_lang = system_ui_language();
        let system_24h = system_prefers_24h_clock();

        let monitors = all_monitors_metrics();
        let mut monitor = primary_monitor_metrics();
        let shell_pid = std::process::id();
        let tracker = Win32WindowTracker;
        let mut model = DockModel::from_config(&config);
        let initial_windows = tracker.list_windows().unwrap_or_default();
        model.sync_windows(&initial_windows, shell_pid);
        let active_app = resolve_active_app(&initial_windows, None, shell_pid);
        let last_active_hwnd = active_app.hwnd;
        let battery = query_battery_status_fast(PowerMode::Balanced);
        let network = NetworkStatus::default();

        // Hide Windows taskbar(s), reserve top menu bar work area across enabled monitors, and
        // spawn 0%-CPU `shell-recovery.exe --watch-pid` failsafe (restored on exit/logoff/crash!).
        let mut taskbar = TaskbarReplacementGuard::new();
        // macOS-style desktop: no Windows drop shadow under app windows while the shell runs
        // (session-only; restored on exit, and by the recovery watchdog after a crash).
        let _window_shadows = WindowShadowGuard::suppress();
        if replace_taskbar || menu_bar_cfg.enabled {
            taskbar.apply_desktop_work_areas(
                &monitors,
                replace_taskbar,
                menu_bar_cfg.enabled,
                menu_bar_cfg.multi_monitor,
                MENU_BAR_HEIGHT_DIP,
            );
            monitor = primary_monitor_metrics();
        }

        let (cw, ch) = DockUiState::required_canvas_size(
            model.items().len() + DockApp::CANVAS_HEADROOM_ITEMS,
            true,
            &theme,
            monitor.screen_rect.width.max(220) as u32,
        );
        let initial_rect = DockApp::compute_window_rect(monitor, cw, ch, &theme, replace_taskbar);

        // 3. Create the shader presenter and the separate native input window.
        let mut window =
            LayeredDockWindow::create(initial_rect).context("failed to create Dock window")?;
        if let Some(error) = window.gpu_glass_error() {
            diag_log(&format!("Dock glass fallback: {error}"));
        }

        // 4. Register emergency exit hotkey (`Ctrl+Alt+Shift+F11`), Spotlight (`Alt+Space`), and off-thread window sync.
        let _hotkey = EmergencyHotkeyGuard::register(window.hwnd()).ok();
        let spotlight_hotkey = if menu_bar_cfg.search_hotkey_enabled {
            SpotlightHotkeyGuard::register(window.hwnd()).ok()
        } else {
            None
        };
        let window_sync = AsyncWindowTracker::start(
            window.hwnd(),
            window.capture_source(),
            taskbar.enforce_handle(),
            initial_windows.clone(),
        )
        .ok();
        let win_hooks = window_sync
            .as_ref()
            .map(|sync| WinEventHookGuard::install_for_tracker(sync, window.hwnd()));

        // 5. Optional AppBar work-area reservation (disabled by default per ADR D7).
        let mut appbar = Win32AppBarHost::new(window.hwnd());
        if reserve_appbar && !replace_taskbar {
            let pill_h = (theme.base_icon_size + theme.pill_padding_y * 2.0 + 18.0).ceil() as i32;
            let _ = appbar.reserve_bottom(pill_h, monitor);
            monitor = primary_monitor_metrics();
        }

        let rect = DockApp::compute_window_rect(monitor, cw, ch, &theme, replace_taskbar);

        // 7. Settle initial UI springs so the very first frame is crisp and idle.
        let mut ui = DockUiState::new();
        let canvas_size = (rect.width as u32, rect.height as u32);
        for _ in 0..90 {
            ui.step(
                1.0 / 60.0,
                model.items(),
                model.pinned_count(),
                model.has_separator(),
                &theme,
                canvas_size,
            );
        }
        let initial_scene = ui.build_scene(
            model.items(),
            model.pinned_count(),
            model.has_separator(),
            &theme,
            canvas_size,
        );

        let menu_styler = Win32MenuStylerGuard::install(appearance.interface.dark(os_dark));
        let (ipc_tx, ipc_rx) = mpsc::channel();
        let _ipc_server = DockIpcServer::start(ipc_tx, window.ipc_wake_handle());
        let initial_hmon = monitors.first().map_or(0, |m| m.hmon_raw);
        let initial_lang = menu_bar_cfg.language.resolve(system_lang);
        let status_worker = SystemStatusWorker::spawn(
            window.hwnd(),
            initial_hmon,
            initial_lang,
            model.pinned().to_vec(),
        );

        let pixel_count = if window.has_gpu_glass() {
            0
        } else {
            (rect.width as usize) * (rect.height as usize)
        };
        let mut icons = Win32IconProvider::new();
        icons.attach_async_loader(window.hwnd());

        let icon_targets = DockIconTargets::new();
        let mut window_animator = WindowAnimator::new(window.dock_hwnd_raw(), icon_targets.clone());
        window_animator.apply_settings(appearance.animations);

        let mut app = DockApp {
            shell_pid,
            config_path,
            reserve_appbar,
            replace_taskbar,
            menu_bar_cfg,
            system_lang,
            system_24h,
            theme,
            appearance,
            os_dark,
            settings_save_after: None,
            monitor,
            monitors,
            window_rect: rect,
            model,
            ui,
            scene: initial_scene,
            top_bar: TopMenuBarHost::new(),
            active_app,
            last_active_hwnd,
            last_windows: initial_windows,
            battery,
            network,
            status_worker,
            window_settle: WindowTopSettleAnimator::new(),
            drag_started_at: None,
            pending_modal: None,
            spotlight_hotkey,
            tracker,
            icon_targets,
            window_animator,
            icons,
            icon_keys: Vec::with_capacity(16),
            icon_key_hashes: Vec::with_capacity(16),
            leaving_icons: HashMap::new(),
            menu_app_id: None,
            is_hovering: false,
            is_animating: false,
            hit_region_mode: HitRegionMode::Unset,
            anim_telemetry: DockAnimTelemetry::new(),
            win_hooks,
            window_sync,
            appbar,
            taskbar,
            menu_styler,
            ipc_rx,
            sentinel: SentinelGuard::spawn(),
            last_tick: Instant::now(),
            started_at: Instant::now(),
            smoke_test_ms: cli.smoke_test_ms,
            hit_mask: vec![0u32; pixel_count],
            frame_buf: vec![0u32; pixel_count],
        };

        // Pre-populate startup icons synchronously so Frame #0 renders crisp icons with zero pop-in.
        app.ensure_all_icons(false);
        app.rebuild_top_bars(&mut window);

        // Best-effort startup sync of the Dock's Liquid Glass theme to any already-running Finder
        // (covers Finder launched before Dock or Dock launched with `--dark`/`--light`).
        {
            let ipc_mode = if app.theme.mode.is_dark() {
                IpcThemeMode::Dark
            } else {
                IpcThemeMode::Light
            };
            let _ = std::thread::Builder::new()
                .name("mako-dock-ipc-tx".to_string())
                .spawn(move || {
                    let _ = send_dock_message(
                        &default_pipe_name(),
                        &DockMessage::ThemeChanged { mode: ipc_mode },
                    );
                });
        }

        // 8. Present initial Dock frame (keep hot render pages resident — no working-set eviction
        //    so the very first hover & right-click are 100% page-fault free!) and enter event loop.
        app.render_and_present(&mut window);
        app.sync_icon_targets();
        diag_log(&format!(
            "started: monitor={:?} work_area={:?} dock_rect={:?} items={} dcomp={} gpu_glass={} gpu_icons={}",
            app.monitor.screen_rect,
            app.monitor.work_area,
            app.window_rect,
            app.model.items().len(),
            window.is_dcomp_active(),
            window.has_gpu_glass(),
            window.has_gpu_glass(),
        ));
        window.run_event_loop(&mut app);

        Ok(())
    }
}
