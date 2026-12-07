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
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::mpsc::{self, Receiver};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use anyhow::Context;
    use platform_windows::{
        BarItemJob, ContextMenuAction, ContextMenuState, DockIpcServer, DockWindowEvent,
        DockWindowHandler, EmergencyHotkeyGuard, GpuDockIcon, GpuDockOverlay, LayeredDockWindow,
        MonitorEntry, PreferencesDraft, SingleInstanceGuard, SpotlightHotkeyGuard,
        SystemStatusWorker, TaskbarReplacementGuard, TopBarEffect, TopBarModalJob, TopMenuBarHost,
        Win32AppBarHost, Win32IconProvider, Win32MenuStylerGuard, Win32WindowTracker,
        WinEventHookGuard, WindowTopSettleAnimator, all_monitors_metrics, enable_per_monitor_v2,
        is_autostart_enabled, open_shell_target, primary_monitor_metrics,
        probe_monitors_window_context, query_battery_status_fast, resolve_active_app,
        run_probe_dwm_visual, set_autostart_enabled, system_prefers_24h_clock, system_ui_language,
    };
    use shell_core::{
        ActiveAppInfo, BatteryStatus, DockCommand, DockConfig, DockModel, DockTheme,
        DockThemeMode, Language, MenuBarConfig, MonitorMetrics, NetworkStatus, PowerMode,
        ScreenRect, TopBarItemId, WindowId, WindowInfo,
    };
    use shell_ipc::{DockMessage, FinderMessage, IpcThemeMode, default_pipe_name, send_dock_message};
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

        let path = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("MakoShell")
            .join("mako-shell.log");
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let line = format!("[{}] {msg}\n", now_epoch_ms());
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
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
                                .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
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
        tint_override: Option<f32>,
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
        icons: Win32IconProvider,
        icon_keys: Vec<String>,
        icon_key_hashes: Vec<u64>,
        menu_app_id: Option<String>,
        is_hovering: bool,
        is_animating: bool,
        hit_region_mode: HitRegionMode,
        anim_telemetry: DockAnimTelemetry,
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

        fn refresh_geometry_and_buffers(&mut self) {
            let (cw, ch) = DockUiState::required_canvas_size(
                self.model.items().len(),
                self.model.has_separator(),
                &self.theme,
                self.monitor.screen_rect.width.max(220) as u32,
            );
            self.window_rect = Self::compute_window_rect(
                self.monitor,
                cw,
                ch,
                &self.theme,
                self.replace_taskbar,
            );
            self.hit_region_mode = HitRegionMode::Unset;
            if !self.frame_buf.is_empty() {
                let pixels = (self.window_rect.width as usize) * (self.window_rect.height as usize);
                self.hit_mask.resize(pixels, 0);
                self.frame_buf.resize(pixels, 0);
            }
        }

        fn ensure_all_icons(&mut self) {
            self.icon_keys.clear();
            self.icon_key_hashes.clear();
            let desired_icon_px = (self.theme.base_icon_size * self.monitor.dpi_scale * 1.75)
                .round()
                .clamp(64.0, 128.0) as u32;
            for item in self.model.items() {
                let key = self.icons.ensure_icon(
                    &item.app_id,
                    &item.exec,
                    item.primary_window(),
                    desired_icon_px,
                );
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

        fn sync_windows(&mut self) -> bool {
            let Ok(windows) = self.tracker.list_windows() else {
                return false;
            };
            let next_active = resolve_active_app(&windows, self.last_active_hwnd, self.shell_pid);
            if let Some(h) = next_active.hwnd {
                self.last_active_hwnd = Some(h);
            }
            let active_changed = next_active != self.active_app;
            self.active_app = next_active;
            self.last_windows = windows;

            let changed = self.model.sync_windows(&self.last_windows, self.shell_pid);
            if changed {
                self.ensure_all_icons();
                self.refresh_geometry_and_buffers();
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
                    self.apply_theme_mode(next_mode, window, true);
                }
                TopBarEffect::ApplyPreferences(draft) => {
                    let bar_changed = draft.menu_bar.enabled != self.menu_bar_cfg.enabled
                        || draft.menu_bar.multi_monitor != self.menu_bar_cfg.multi_monitor;
                    let taskbar_changed = draft.replace_taskbar != self.replace_taskbar;
                    self.menu_bar_cfg = draft.menu_bar;
                    self.replace_taskbar = draft.replace_taskbar;
                    let _ = set_autostart_enabled(draft.autostart);
                    if draft.theme_mode != self.theme.mode {
                        self.apply_theme_mode(draft.theme_mode, window, true);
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
                    self.top_bar.destroy_all();
                    self.taskbar.restore();
                    window.request_quit();
                }
            }
        }

        fn install_gpu_hit_region(&mut self, window: &mut LayeredDockWindow, force_tight: bool) {
            let pill = self.scene.pill_rect;
            let pill_arr = [pill.x, pill.y, pill.width, pill.height];
            if !force_tight && self.is_animating {
                if self.hit_region_mode == HitRegionMode::HoverEnvelope {
                    return;
                }
                if self.is_hovering {
                    let extra_top = (self.theme.base_icon_size
                        * (self.theme.max_magnification - 1.0)
                        + 18.0)
                        .ceil();
                    let cw = self.window_rect.width as f32;
                    let env_x = (pill.x - 48.0).max(4.0);
                    let env_r = (pill.right() + 48.0).min((cw - 4.0).max(env_x + 16.0));
                    let env_y = (pill.y - extra_top).max(0.0);
                    let env = [env_x, env_y, env_r - env_x, (pill.bottom() - env_y).max(16.0)];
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
                self.ensure_all_icons();
            }

            let pill = self.scene.pill_rect;
            if window.has_gpu_glass() {
                let gpu_icons: Vec<GpuDockIcon<'_>> = self
                    .scene
                    .icons
                    .iter()
                    .enumerate()
                    .map(|(i, slot)| {
                        let key = self.icon_key_hashes.get(i).copied().unwrap_or(i as u64);
                        let bitmap = self
                            .icon_keys
                            .get(i)
                            .and_then(|k| self.icons.get_cached(k));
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
                self.icon_keys.iter().map(|key| self.icons.get_cached(key)),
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

        fn save_config(&self) {
            let mut cfg = self.model.to_config(
                self.theme.mode,
                self.theme.base_icon_size,
                self.theme.max_magnification,
                self.reserve_appbar,
                self.replace_taskbar,
            );
            cfg.tint_level = self.tint_override.map(|_| self.theme.tint_level);
            cfg.menu_bar = self.menu_bar_cfg.clone();
            let _ = cfg.save(&self.config_path);
        }

        fn apply_theme_mode(
            &mut self,
            next_mode: DockThemeMode,
            window: &mut LayeredDockWindow,
            broadcast_to_finder: bool,
        ) {
            self.theme = DockTheme::from_mode(next_mode)
                .with_overrides(self.theme.base_icon_size, self.theme.max_magnification)
                .with_tint_level(self.tint_override);
            self.menu_styler.set_dark_mode(self.theme.mode.is_dark());
            self.save_config();
            self.render_and_present(window);
            if !self.top_bar.is_empty() {
                self.top_bar
                    .present_all(&self.theme, self.battery, &self.network);
            }

            if broadcast_to_finder {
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
            !matches!(DockUiState::hit_test(&self.scene, local_x, local_y), HitResult::None)
        }

        fn on_event(&mut self, window: &mut LayeredDockWindow, event: DockWindowEvent) {
            self.sentinel.beat();

            match event {
                DockWindowEvent::HeartbeatTick => {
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
                    if !self.is_animating && let Err(error) = window.present_gpu_backdrop() {
                        diag_log(&error.to_string());
                    }
                }
                DockWindowEvent::LeftClick(lx, ly) => {
                    if let HitResult::Item(idx) = DockUiState::hit_test(&self.scene, lx, ly) {
                        self.ui.trigger_bounce(idx);
                        self.wake_animation(window);
                        let is_finder = self.model.items().get(idx).is_some_and(|it| {
                            it.app_id.eq_ignore_ascii_case("mako-finder")
                                || it.exec.eq_ignore_ascii_case("mako-finder.exe")
                        });
                        if is_finder {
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
                            if shell_ipc::send_dock_message(
                                &shell_ipc::default_pipe_name(),
                                &shell_ipc::DockMessage::OpenAt { path: initial_dir },
                            )
                            .is_ok()
                            {
                                let _ = shell_ipc::send_dock_message(
                                    &shell_ipc::default_pipe_name(),
                                    &shell_ipc::DockMessage::ThemeChanged { mode: ipc_mode },
                                );
                                return;
                            }
                        }
                        if let Some(cmd) = self.model.click_action(idx) {
                            match cmd {
                                DockCommand::LaunchApp { exec, mut args } => {
                                    let is_finder_exec =
                                        exec.eq_ignore_ascii_case("mako-finder.exe");
                                    let resolved = if is_finder_exec
                                        && let Ok(cur) = std::env::current_exe()
                                        && let Some(dir) = cur.parent()
                                        && dir.join("mako-finder.exe").exists()
                                    {
                                        dir.join("mako-finder.exe").to_string_lossy().into_owned()
                                    } else {
                                        exec
                                    };
                                    if is_finder_exec
                                        && !args.iter().any(|a| a == "--dark" || a == "--light")
                                    {
                                        args.push(if self.theme.mode.is_dark() {
                                            "--dark".to_string()
                                        } else {
                                            "--light".to_string()
                                        });
                                    }
                                    let _ = self.tracker.launch(&resolved, &args);
                                }
                                DockCommand::FocusOrToggleWindow(win_id) => {
                                    let _ = self.tracker.focus_or_toggle(win_id);
                                }
                                DockCommand::CloseWindow(win_id) => {
                                    let _ = self.tracker.close_window(win_id);
                                }
                                DockCommand::PinChanged => self.save_config(),
                                DockCommand::ExitShell => window.request_quit(),
                            }
                        }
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
                        && let Some(slot) = self.scene.icons.get(idx)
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
                                self.ensure_all_icons();
                                self.refresh_geometry_and_buffers();
                                self.render_and_present(window);
                            }
                        }
                        ContextMenuAction::UnpinItem => {
                            if let Some(idx) = hit_idx
                                && self.model.unpin_item(idx)
                            {
                                self.save_config();
                                self.ensure_all_icons();
                                self.refresh_geometry_and_buffers();
                                self.render_and_present(window);
                            }
                        }
                        ContextMenuAction::CloseWindow => {
                            if let Some(idx) = hit_idx
                                && let Some(win_id) =
                                    self.model.items().get(idx).and_then(|i| i.primary_window())
                            {
                                let _ = self.tracker.close_window(win_id);
                            }
                        }
                        ContextMenuAction::OpenPreferences => {
                            self.pending_modal = Some(DeferredTopBarModal::Preferences);
                            window.queue_top_bar_modal();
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
                            let next_mode = match self.theme.mode {
                                DockThemeMode::Light => DockThemeMode::Dark,
                                DockThemeMode::Dark => DockThemeMode::Light,
                                DockThemeMode::DynamicLight => DockThemeMode::DynamicDark,
                                DockThemeMode::DynamicDark => DockThemeMode::DynamicLight,
                            };
                            self.apply_theme_mode(next_mode, window, true);
                        }
                        ContextMenuAction::ExitShell => {
                            self.top_bar.destroy_all();
                            self.taskbar.restore();
                            window.request_quit();
                        }
                    }
                }
                DockWindowEvent::WindowsDirty => {
                    let dragging = self.is_dragging_window();
                    self.taskbar.enforce_hidden_if_unfocused(dragging);
                    window.refresh_live_capture();
                    if self.sync_windows() {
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
                    {
                        self.pending_modal = Some(DeferredTopBarModal::Item {
                            monitor_idx,
                            item_id,
                        });
                        window.queue_top_bar_modal();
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
                    self.pending_modal = Some(DeferredTopBarModal::Spotlight);
                    window.queue_top_bar_modal();
                }
                DockWindowEvent::IpcWake => {
                    while let Ok(msg) = self.ipc_rx.try_recv() {
                        if let FinderMessage::ThemeChanged { mode } = msg {
                            let want_dark = matches!(mode, IpcThemeMode::Dark);
                            let next_mode = match (self.theme.mode.is_dynamic(), want_dark) {
                                (true, true) => DockThemeMode::DynamicDark,
                                (true, false) => DockThemeMode::DynamicLight,
                                (false, true) => DockThemeMode::Dark,
                                (false, false) => DockThemeMode::Light,
                            };
                            if self.theme.mode != next_mode {
                                // Apply without re-broadcasting to avoid Dock <-> Finder IPC loops.
                                self.apply_theme_mode(next_mode, window, false);
                            }
                        }
                    }
                }
                DockWindowEvent::DisplayOrWallpaperChanged => {
                    window.refresh_live_capture();
                    let next_mon = primary_monitor_metrics();
                    let screen_changed = next_mon.screen_rect != self.monitor.screen_rect
                        || (next_mon.dpi_scale - self.monitor.dpi_scale).abs() > 1e-3;
                    self.monitor = next_mon;
                    if screen_changed {
                        self.apply_appbar_if_enabled();
                        self.rebuild_top_bars(window);
                        self.refresh_geometry_and_buffers();
                        self.render_and_present(window);
                    }
                }
                DockWindowEvent::EmergencyExitHotkey | DockWindowEvent::CloseRequested => {
                    self.top_bar.destroy_all();
                    self.taskbar.restore();
                    window.request_quit();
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

        let theme_mode = cli.theme_override.unwrap_or(config.theme);
        let theme = DockTheme::from_mode(theme_mode)
            .with_overrides(config.icon_size, config.max_magnification)
            .with_tint_level(config.tint_level);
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
            model.items().len(),
            model.has_separator(),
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

        // 4. Register emergency exit hotkey (`Ctrl+Alt+Shift+F11`), Spotlight (`Alt+Space`), and live window hooks.
        let _hotkey = EmergencyHotkeyGuard::register(window.hwnd()).ok();
        let spotlight_hotkey = if menu_bar_cfg.search_hotkey_enabled {
            SpotlightHotkeyGuard::register(window.hwnd()).ok()
        } else {
            None
        };
        let _win_hooks = WinEventHookGuard::install(window.hwnd());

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

        let menu_styler = Win32MenuStylerGuard::install(theme.mode.is_dark());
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
        let mut app = DockApp {
            shell_pid,
            config_path,
            reserve_appbar,
            replace_taskbar,
            menu_bar_cfg,
            system_lang,
            system_24h,
            theme,
            tint_override: config.tint_level,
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
            icons: Win32IconProvider::new(),
            icon_keys: Vec::with_capacity(16),
            icon_key_hashes: Vec::with_capacity(16),
            menu_app_id: None,
            is_hovering: false,
            is_animating: false,
            hit_region_mode: HitRegionMode::Unset,
            anim_telemetry: DockAnimTelemetry::new(),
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

        app.ensure_all_icons();
        app.rebuild_top_bars(&mut window);

        // 8. Present initial Dock frame (keep hot render pages resident — no working-set eviction
        //    so the very first hover & right-click are 100% page-fault free!) and enter event loop.
        app.render_and_present(&mut window);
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
