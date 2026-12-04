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
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use anyhow::Context;
    use platform_windows::{
        ContextMenuAction, ContextMenuState, DockWindowEvent, DockWindowHandler, DxgiLiveBackdrop,
        EmergencyHotkeyGuard, LayeredDockWindow, SingleInstanceGuard, TaskbarReplacementGuard,
        Win32AppBarHost, Win32IconProvider, Win32MenuStylerGuard, Win32WallpaperBackdrop,
        Win32WindowTracker, WinEventHookGuard, enable_per_monitor_v2, is_autostart_enabled,
        primary_monitor_metrics, set_autostart_enabled,
    };
    use shell_core::{
        DockCommand, DockConfig, DockModel, DockTheme, DockThemeMode, IconBitmap, MonitorMetrics,
        ScreenRect,
    };
    use shell_ports::{AppBarHost, AppLauncher, BackdropProvider, PortError, WindowTracker};
    use shell_render::TidalGlassDockRenderer;
    use shell_ui::{DOCK_SHADOW_PAD_BOTTOM, DockRenderScene, DockUiState, HitResult};

    struct CliOptions {
        reserve_appbar: bool,
        replace_taskbar_override: Option<bool>,
        theme_override: Option<DockThemeMode>,
        config_path: Option<PathBuf>,
        smoke_test_ms: Option<u64>,
    }

    impl CliOptions {
        fn parse() -> Self {
            let mut opts = Self {
                reserve_appbar: false,
                replace_taskbar_override: None,
                theme_override: None,
                config_path: None,
                smoke_test_ms: None,
            };
            let mut args = std::env::args().skip(1);
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--reserve-appbar" => opts.reserve_appbar = true,
                    "--replace-taskbar" => opts.replace_taskbar_override = Some(true),
                    "--keep-taskbar" => opts.replace_taskbar_override = Some(false),
                    "--dark" => opts.theme_override = Some(DockThemeMode::Dark),
                    "--light" => opts.theme_override = Some(DockThemeMode::Light),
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

    struct DockApp {
        shell_pid: u32,
        config_path: PathBuf,
        reserve_appbar: bool,
        replace_taskbar: bool,
        theme: DockTheme,
        monitor: MonitorMetrics,
        window_rect: ScreenRect,
        model: DockModel,
        ui: DockUiState,
        scene: DockRenderScene,
        renderer: TidalGlassDockRenderer,
        tracker: Win32WindowTracker,
        icons: Win32IconProvider,
        icon_keys: Vec<String>,
        menu_app_id: Option<String>,
        /// Lazily initialized only if BOTH DXGI and GDI live capture fail (saves ~8.3 MB + WIC DLLs!).
        wallpaper_backdrop: Option<Win32WallpaperBackdrop>,
        live_backdrop: Option<DxgiLiveBackdrop>,
        has_live_frame: bool,
        is_hovering: bool,
        backdrop_version: u64,
        is_animating: bool,
        appbar: Win32AppBarHost,
        taskbar: TaskbarReplacementGuard,
        menu_styler: Win32MenuStylerGuard,
        sentinel: SentinelGuard,
        last_tick: Instant,
        last_live_frame: Option<Instant>,
        live_fps_window_start: Instant,
        live_fps_frames: u32,
        live_render_us_sum: u64,
        live_present_us_sum: u64,
        started_at: Instant,
        smoke_test_ms: Option<u64>,
        /// Captured pixels on the legacy path, alpha mask with HostBackdrop.
        backdrop_buf: Vec<u32>,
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
            let next_rect = Self::compute_window_rect(
                self.monitor,
                cw,
                ch,
                &self.theme,
                self.replace_taskbar,
            );
            let rect_changed = next_rect != self.window_rect;
            self.window_rect = next_rect;
            if let Some(live) = &self.live_backdrop {
                live.set_dock_rect(self.window_rect);
            }
            let pixels = (self.window_rect.width as usize) * (self.window_rect.height as usize);
            if self.backdrop_buf.len() != pixels {
                self.backdrop_buf.resize(pixels, 0);
                if self.backdrop_buf.capacity() > pixels.saturating_mul(2) {
                    self.backdrop_buf.shrink_to_fit();
                }
            }
            if self.frame_buf.len() != pixels {
                self.frame_buf.resize(pixels, 0);
                if self.frame_buf.capacity() > pixels.saturating_mul(2) {
                    self.frame_buf.shrink_to_fit();
                }
            }
            if rect_changed || !self.has_live_frame {
                self.sync_backdrop_from_live_strip();
            }
        }

        fn sample_emergency_wallpaper_fallback(&mut self) {
            let monitor = self.monitor;
            let wp = self.wallpaper_backdrop.get_or_insert_with(|| {
                let mut w = Win32WallpaperBackdrop::new();
                let _ = w.refresh(monitor);
                w
            });
            wp.sample_rect(self.window_rect, &mut self.backdrop_buf);
            self.backdrop_version = self.backdrop_version.wrapping_add(1);
        }

        /// Slices `self.window_rect` from the cached full-width live desktop strip (never falling
        /// back to static wallpaper once live capture is seeded!).
        fn sync_backdrop_from_live_strip(&mut self) {
            let Some(live) = &self.live_backdrop else {
                return;
            };
            if live.consume_frame_rect(self.window_rect, &mut self.backdrop_buf) {
                self.has_live_frame = true;
                self.backdrop_version = self.backdrop_version.wrapping_add(1);
            } else if !self.has_live_frame {
                // Emergency fallback only if BOTH DXGI and GDI BitBlt failed (e.g. headless session).
                self.sample_emergency_wallpaper_fallback();
            }
        }

        fn ensure_all_icons(&mut self) {
            self.icon_keys.clear();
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
                self.icon_keys.push(key);
            }
            self.icons.retain_keys(&self.icon_keys);
        }

        fn sync_windows(&mut self) -> bool {
            let Ok(windows) = self.tracker.list_windows() else {
                return false;
            };
            let changed = self.model.sync_windows(&windows, self.shell_pid);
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
            changed
        }

        fn render_and_present(&mut self, window: &mut LayeredDockWindow) {
            let cw = self.window_rect.width as u32;
            let ch = self.window_rect.height as u32;
            self.scene = self.ui.build_scene(
                self.model.items(),
                self.model.pinned_count(),
                self.model.has_separator(),
                &self.theme,
                (cw, ch),
            );

            if self.icon_keys.len() != self.model.items().len() {
                self.ensure_all_icons();
            }

            // Zero-clone borrow of cached Retina icons!
            let fallback = IconBitmap::new(1, 1, vec![0]);
            let icon_refs: Vec<&IconBitmap> = self
                .icon_keys
                .iter()
                .map(|k| self.icons.get_cached(k).unwrap_or(&fallback))
                .collect();

            let t0 = Instant::now();
            let compositor = window.has_host_backdrop();
            if compositor {
                self.renderer.render_compositor_layers(
                    &self.scene,
                    &self.theme,
                    &icon_refs,
                    &mut self.backdrop_buf,
                    &mut self.frame_buf,
                );
            } else {
                self.renderer.render_dock_cached(
                    &self.scene,
                    &self.theme,
                    &icon_refs,
                    &self.backdrop_buf,
                    self.backdrop_version,
                    &mut self.frame_buf,
                );
            }
            let t1 = Instant::now();
            let result = if compositor {
                window.present_composited(self.window_rect, &self.backdrop_buf, &self.frame_buf)
            } else {
                window.present(self.window_rect, &self.frame_buf)
            };
            if let Err(err) = result {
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
            let t2 = Instant::now();

            // Record lightweight telemetry strictly during active live backdrop bursts so we can
            // verify actual delivered FPS against the monitor's refresh rate (e.g. 120 Hz).
            if self.last_live_frame.is_some()
                && !self.is_animating
                && let Some(live) = &self.live_backdrop
            {
                self.live_fps_frames += 1;
                self.live_render_us_sum += (t1 - t0).as_micros() as u64;
                self.live_present_us_sum += (t2 - t1).as_micros() as u64;
                let elapsed = self.live_fps_window_start.elapsed();
                if elapsed >= Duration::from_secs(2) && self.live_fps_frames >= 10 {
                    let secs = elapsed.as_secs_f64();
                    let fps = self.live_fps_frames as f64 / secs;
                    let avg_r = self.live_render_us_sum as f64 / self.live_fps_frames as f64 / 1000.0;
                    let avg_p = self.live_present_us_sum as f64 / self.live_fps_frames as f64 / 1000.0;
                    let ds = live.take_stats();
                    let dxgi_fps = ds.captured_frames as f64 / secs;
                    let avg_copy = if ds.captured_frames > 0 {
                        ds.copy_us_sum as f64 / ds.captured_frames as f64 / 1000.0
                    } else {
                        0.0
                    };
                    diag_log(&format!(
                        "live_telemetry: fps={fps:.1} avg_render={avg_r:.2}ms avg_present={avg_p:.2}ms frames={} dxgi={} dxgi_fps={dxgi_fps:.1} dxgi_copy={avg_copy:.2}ms dropped={}",
                        self.live_fps_frames,
                        ds.dxgi_active,
                        ds.dropped_coalesced,
                    ));
                    self.live_fps_window_start = Instant::now();
                    self.live_fps_frames = 0;
                    self.live_render_us_sum = 0;
                    self.live_present_us_sum = 0;
                }
            }
        }

        fn wake_animation(&mut self, window: &mut LayeredDockWindow) {
            if !self.is_animating {
                self.last_tick = Instant::now();
                self.is_animating = true;
                window.set_animating(true);
            }
        }

        fn save_config(&self) {
            let cfg = self.model.to_config(
                self.theme.mode,
                self.theme.base_icon_size,
                self.theme.max_magnification,
                self.reserve_appbar,
                self.replace_taskbar,
            );
            let _ = cfg.save(&self.config_path);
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
                        window.request_quit();
                    }
                    if !self.is_animating
                        && let Some(t) = self.last_live_frame
                        && t.elapsed() >= Duration::from_millis(600)
                    {
                        self.last_live_frame = None;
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
                    let dt = (now - self.last_tick).as_secs_f32().clamp(0.004, 0.05);
                    self.last_tick = now;

                    let still_moving = self.ui.step(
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
                    self.render_and_present(window);
                    if !still_moving {
                        self.is_animating = false;
                        window.set_animating(false);
                    }
                }
                DockWindowEvent::LiveFrameReady => {
                    let Some(live) = &self.live_backdrop else {
                        return;
                    };
                    // Instant DWM VSync notification from the DXGI worker thread (60/120/144 Hz 1:1!).
                    if live.consume_frame_rect(self.window_rect, &mut self.backdrop_buf) {
                        self.has_live_frame = true;
                        self.backdrop_version = self.backdrop_version.wrapping_add(1);
                        if self.last_live_frame.is_none() {
                            self.live_fps_window_start = Instant::now();
                            self.live_fps_frames = 0;
                            self.live_render_us_sum = 0;
                            self.live_present_us_sum = 0;
                            let _ = live.take_stats();
                        }
                        self.last_live_frame = Some(Instant::now());
                        if !self.is_animating {
                            self.render_and_present(window);
                        }
                    }
                }
                DockWindowEvent::LeftClick(lx, ly) => {
                    if let HitResult::Item(idx) = DockUiState::hit_test(&self.scene, lx, ly) {
                        self.ui.trigger_bounce(idx);
                        self.wake_animation(window);
                        if let Some(cmd) = self.model.click_action(idx) {
                            match cmd {
                                DockCommand::LaunchApp { exec, args } => {
                                    let _ = self.tracker.launch(&exec, &args);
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
                        ContextMenuAction::ToggleReplaceTaskbar => {
                            self.replace_taskbar = !self.replace_taskbar;
                            if self.replace_taskbar {
                                self.taskbar.activate(self.monitor);
                            } else {
                                self.taskbar.restore();
                            }
                            self.monitor = primary_monitor_metrics();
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
                            };
                            self.theme = DockTheme::from_mode(next_mode).with_overrides(
                                self.theme.base_icon_size,
                                self.theme.max_magnification,
                            );
                            self.menu_styler
                                .set_dark_mode(self.theme.mode == DockThemeMode::Dark);
                            if let Err(error) = window.refresh_compositor_material(&self.theme) {
                                diag_log(&error.to_string());
                            }
                            self.save_config();
                            self.render_and_present(window);
                        }
                        ContextMenuAction::ExitShell => {
                            self.taskbar.restore();
                            window.request_quit();
                        }
                    }
                }
                DockWindowEvent::WindowsDirty => {
                    self.taskbar.enforce_hidden_if_unfocused();
                    if self.sync_windows() {
                        if self.ui.is_animating() {
                            self.wake_animation(window);
                        }
                        self.render_and_present(window);
                    }
                }
                DockWindowEvent::DisplayOrWallpaperChanged => {
                    if let Err(error) = window.refresh_compositor_material(&self.theme) {
                        diag_log(&error.to_string());
                    }
                    let next_mon = primary_monitor_metrics();
                    let screen_changed = next_mon.screen_rect != self.monitor.screen_rect
                        || (next_mon.dpi_scale - self.monitor.dpi_scale).abs() > 1e-3;
                    self.monitor = next_mon;
                    if screen_changed {
                        if let Some(ref mut wp) = self.wallpaper_backdrop {
                            let _ = wp.refresh(self.monitor);
                        }
                        if let Some(live) = &mut self.live_backdrop {
                            live.reset_for_monitor(self.monitor, self.window_rect);
                        }
                        self.has_live_frame = false;
                        self.apply_appbar_if_enabled();
                        self.refresh_geometry_and_buffers();
                        self.render_and_present(window);
                    }
                }
                DockWindowEvent::EmergencyExitHotkey | DockWindowEvent::CloseRequested => {
                    self.taskbar.restore();
                    window.request_quit();
                }
            }
        }
    }

    pub fn run() -> anyhow::Result<()> {
        // 1. Per-Monitor v2 DPI awareness before any Win32 window or monitor queries.
        enable_per_monitor_v2();

        // 2. Single-instance mutex (clean exit if already running).
        let _single_instance = match SingleInstanceGuard::acquire() {
            Ok(guard) => guard,
            Err(PortError::AlreadyRunning) => return Ok(()),
            Err(e) => return Err(e).context("failed to acquire single-instance mutex"),
        };

        let cli = CliOptions::parse();
        let config_path = cli.config_path.unwrap_or_else(default_config_path);
        let config = DockConfig::load_or_create(&config_path)
            .with_context(|| format!("failed to load dock config at {}", config_path.display()))?;

        let theme_mode = cli.theme_override.unwrap_or(config.theme);
        let theme = DockTheme::from_mode(theme_mode)
            .with_overrides(config.icon_size, config.max_magnification);
        let reserve_appbar = cli.reserve_appbar || config.reserve_appbar;
        let replace_taskbar = cli
            .replace_taskbar_override
            .unwrap_or(config.replace_taskbar);

        let mut monitor = primary_monitor_metrics();
        let shell_pid = std::process::id();
        let tracker = Win32WindowTracker;
        let mut model = DockModel::from_config(&config);
        if let Ok(windows) = tracker.list_windows() {
            model.sync_windows(&windows, shell_pid);
        }

        // Hide Windows taskbar(s) and spawn 0%-CPU `shell-recovery.exe --watch-pid` failsafe
        // if `replace_taskbar` is enabled (automatically restored on exit, logoff, or crash!).
        let mut taskbar = TaskbarReplacementGuard::new();
        if replace_taskbar {
            taskbar.activate(monitor);
            monitor = primary_monitor_metrics();
        }

        let (cw, ch) = DockUiState::required_canvas_size(
            model.items().len(),
            model.has_separator(),
            &theme,
            monitor.screen_rect.width.max(220) as u32,
        );
        let initial_rect = DockApp::compute_window_rect(monitor, cw, ch, &theme, replace_taskbar);

        // 3. Try the compositor-owned backdrop before starting desktop capture.
        let mut window =
            LayeredDockWindow::create(initial_rect, &theme).context("failed to create Dock window")?;
        if let Some(error) = window.host_backdrop_error() {
            diag_log(&format!("HostBackdrop unavailable, using desktop capture: {error}"));
        }

        // 4. Register emergency exit hotkey (`Ctrl+Alt+Shift+F11`) and live window hooks.
        let _hotkey = EmergencyHotkeyGuard::register(window.hwnd()).ok();
        let _win_hooks = WinEventHookGuard::install(window.hwnd());

        // 5. Optional AppBar work-area reservation (disabled by default per ADR D7).
        let mut appbar = Win32AppBarHost::new(window.hwnd());
        if reserve_appbar && !replace_taskbar {
            let pill_h = (theme.base_icon_size + theme.pill_padding_y * 2.0 + 18.0).ceil() as i32;
            let _ = appbar.reserve_bottom(pill_h, monitor);
            monitor = primary_monitor_metrics();
        }

        // 6. Start desktop capture only when Windows cannot render the backdrop itself.
        let rect = DockApp::compute_window_rect(monitor, cw, ch, &theme, replace_taskbar);
        let live_backdrop = (!window.has_host_backdrop()).then(|| {
            let mut live = DxgiLiveBackdrop::new();
            live.start(window.hwnd(), monitor, rect);
            live
        });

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

        let menu_styler = Win32MenuStylerGuard::install(theme.mode == DockThemeMode::Dark);

        let pixel_count = (rect.width as usize) * (rect.height as usize);
        let mut app = DockApp {
            shell_pid,
            config_path,
            reserve_appbar,
            replace_taskbar,
            theme,
            monitor,
            window_rect: rect,
            model,
            ui,
            scene: initial_scene,
            renderer: TidalGlassDockRenderer::new(),
            tracker,
            icons: Win32IconProvider::new(),
            icon_keys: Vec::with_capacity(16),
            menu_app_id: None,
            wallpaper_backdrop: None,
            live_backdrop,
            has_live_frame: false,
            is_hovering: false,
            backdrop_version: 0,
            is_animating: false,
            appbar,
            taskbar,
            menu_styler,
            sentinel: SentinelGuard::spawn(),
            last_tick: Instant::now(),
            last_live_frame: None,
            live_fps_window_start: Instant::now(),
            live_fps_frames: 0,
            live_render_us_sum: 0,
            live_present_us_sum: 0,
            started_at: Instant::now(),
            smoke_test_ms: cli.smoke_test_ms,
            backdrop_buf: vec![0u32; pixel_count],
            frame_buf: vec![0u32; pixel_count],
        };

        app.ensure_all_icons();
        app.sync_backdrop_from_live_strip();

        // 8. Present initial Dock frame (keep hot render pages resident — no working-set eviction
        //    so the very first hover & right-click are 100% page-fault free!) and enter event loop.
        app.render_and_present(&mut window);
        let opaque_px = app.frame_buf.iter().filter(|&&p| (p >> 24) > 0).count();
        diag_log(&format!(
            "started: monitor={:?} dock_rect={:?} items={} dcomp={} host_backdrop={} dxgi={} live_strip={} visible_px={}/{}",
            app.monitor.screen_rect,
            app.window_rect,
            app.model.items().len(),
            window.is_dcomp_active(),
            window.has_host_backdrop(),
            app.live_backdrop.as_ref().is_some_and(DxgiLiveBackdrop::is_dxgi_active),
            app.live_backdrop.as_ref().is_some_and(DxgiLiveBackdrop::has_live_strip),
            opaque_px,
            app.frame_buf.len()
        ));
        window.run_event_loop(&mut app);

        Ok(())
    }
}
