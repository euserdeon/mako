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
    use std::cell::Cell;
    use std::collections::{HashMap, HashSet};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use anyhow::Context;
    use platform_windows::control::{
        ControlRequest, ControlServer, DockWord,
        consent::{self, Leave},
        display_at, note_dock_frames, program_began,
    };
    use platform_windows::elevation::{
        can_elevate, is_elevated, start_as_user, start_elevated, stay_within_reach,
    };
    use platform_windows::dock_edge::{
        CoverWatch, EdgeTrigger, edge_strip, full_screen_class, full_screen_window,
        pointer_near_edge, windows_cover,
    };
    use platform_windows::launcher::{
        DockGlass, DockSide, close_launcher, dock_glass_on, forget_dock_glass, launcher_open,
        launcher_open_on, publish_dock_glass,
    };
    use platform_windows::dock_name::{DockNameService, NameStage};
    use platform_windows::logs::{self, Log};
    use platform_windows::custom_icons;
    use platform_windows::site_apps;
    use platform_windows::{
        AlertLook, AlertService, AppBarEdge, AppBarNotice, AsyncStackPreviewBuilder,
        AsyncTrashMonitor,
        AsyncTrayRefresher, AsyncWindowTracker, BarItemJob, CARRIES_FOR_ISLAND, CaptureSource, CatalogUpdates, ClipboardHistoryService, Clips, IslandService, carry_for_island,
        ContextMenuAction, DesktopService,
        ContextMenuState, ContextMenuWindowEntry, DisplayInfo, DockIconTargets, DockIpcServer,
        DockLaunchTrace, DockPlace,
        DockWakeHandle, DockWindowEvent, DockWindowHandler, EmergencyHotkeyGuard, FocusReturn,
        GlassCaptures,
        GpuDockIcon, GpuDockOverlay, LayeredDockWindow, MediaWatcher, MissionAction,
        MissionControlService, MissionRequest, MonitorEntry, PanelOutcome,
        SingleInstanceGuard, ShortcutConfig, SpotlightHotkeyGuard, SwitcherAction, SystemHudService,
        SystemShortcuts, SystemStatusWorker, TaskbarReplacementGuard, TickClock, TilingHotkeysGuard,
        TopBarEffect, TopBarModalJob, TopMenuBarHost, TraySyncSlot, Win32AppBarHost,
        Win32IconProvider, Win32MenuStylerGuard, Win32WindowTracker, WinEventHookGuard,
        WindowAnimator, WindowShadowGuard, TitleStripAction, TitleStripLook, TitleStripService, WindowSwitcherService, WindowTopSettleAnimator,
        all_monitors_metrics, apply_desktop_wallpaper,
        default_downloads_folder, display_metrics, display_rect_of_window, displays, share_dock_config_path,
        displays_changed, clip_aim, clipboard_panel_open, emoji_aim, emoji_picker_open, enable_per_monitor_v2, end_process_after, execute_tile_action, is_active_window,
        is_autostart_enabled, monitor_at, open_folder_in_explorer, open_shell_target, pointer_monitor,
        prepare_emoji_picker, spawn_tell_settings, trace_dock_frame, tracing,
        primary_monitor_metrics,
        probe_monitors_window_context, query_battery_status_fast, refresh_scope_for_item,
        restore_leftover_taskbar_state, run_probe_dwm_visual,
        set_autostart_enabled, shell_diag, show_tile_preview, shutdown_recovery_watchdog,
        spawn_drop_paths_into_folder, spawn_empty_recycle_bin, spawn_launch_app,
        spawn_move_paths_to_trash, started_app, spawn_notify_activity, spawn_notify_calendar,
        spawn_notify_calculator, spawn_notify_media, spawn_notify_notes,
        spawn_notify_finder, spawn_notify_finder_language,
        spawn_notify_settings, spawn_open_activity, spawn_open_calculator,
        spawn_open_or_launch_finder,
        spawn_open_recycle_bin,
        spawn_open_settings, spawn_open_settings_page, spawn_pick_stack_folder,
        spawn_show_in_finder_or_explorer,
        system_prefers_24h_clock, system_ui_language,
        wait_answering_messages, windows_apps_use_dark_theme,
    };
    use shell_core::display::{extra_dock_displays, filters_by_display, reconcile_docks};
    use shell_core::dock_visibility::NEAR_EDGE_DIPS;
    use shell_core::{ IslandModule,
        Appearance, BatteryStatus, DockCommand, DockConfig, DockDisplays,
        DockHideMode, DockModel, DockPosition, DockSlide, DockTheme, DockThemeMode,
        DockUtilityKind,
        DockVisibility, GlassMode, IconBitmap, InterfaceTheme, Language, MAX_PINNED_TRAY_BAR_ICONS,
        MediaPlaybackState, MenuBarConfig,
        MonitorMetrics, NetworkStatus, PinnedApp, PinnedStack, PowerMode, ScreenRect,
        SpotlightItem, TileHistory,
        TopBarItemId,
        TopBarSystemItem, TrayIconEntry, VisibilityInput, WindowId, WindowInfo,
        build_open_window_spotlight_items, dock_anchor_for, format_now_playing_pill,
        select_pinned_tray_items, should_show_in_dock, ui_strings,
    };
    use shell_ipc::control::{
        ControlCommand, ControlReply, DockHold, DockState, Refusal, SwitcherStep, WindowAction,
    };
    use shell_ipc::{
        ActivityMessage, CalculatorMessage, DockMessage, FinderMessage, IpcThemeMode,
        SettingsMessage, default_pipe_name, send_dock_message,
    };
    use shell_ports::{AppBarHost, PortError, WindowTracker};
    use shell_render::TidalGlassDockRenderer;
    use shell_ui::{
        DOCK_SHADOW_PAD_BOTTOM, DockDragOutcome, DockRenderScene, DockUiState, HitResult,
        IconSlotLayout, RectF, menu_bar_strip_dip, name_stage,
    };

    /// Quitting the shell never takes longer: what is still running then ends with the process.
    const EXIT_DEADLINE: Duration = Duration::from_secs(5);
    /// How long the main Dock waits for the other Docks to give their strips back.
    const OTHER_DOCKS_STOP_WAIT: Duration = Duration::from_millis(1500);

    /// Not as an administrator this once, whatever Settings say (`mako-ctl restart`).
    const WITHOUT_ADMIN: &str = "--without-admin";
    /// It follows a Mako that lost the graphics card: once for each of them in a row.
    const CARD_LOST: &str = "--card-lost";
    /// A Mako that had the card for less time than this lost it soon.
    const LOST_SOON: Duration = Duration::from_secs(10 * 60);
    /// So many in a row that lost it soon are not followed by another one.
    const MOST_LOSSES: usize = 3;

    struct CliOptions {
        probe_dwm_visual: bool,
        reserve_appbar: bool,
        replace_taskbar_override: Option<bool>,
        theme_override: Option<DockThemeMode>,
        config_path: Option<PathBuf>,
        smoke_test_ms: Option<u64>,
        show_welcome: bool,
        without_admin: bool,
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
                show_welcome: false,
                without_admin: false,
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
                    "--welcome" => opts.show_welcome = true,
                    WITHOUT_ADMIN => opts.without_admin = true,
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

    fn shortcut_config(appearance: &Appearance) -> ShortcutConfig {
        ShortcutConfig {
            launcher_win_tap: appearance.dock.launcher_key,
            finder_win_e: appearance.defaults.finder_win_e,
            activity_ctrl_shift_esc: appearance.defaults.activity_ctrl_shift_esc,
            mission_win_tab: appearance.mission_control.win_tab,
            emoji_win_dot: appearance.defaults.emoji_win_dot,
            clipboard_win_v: appearance.clipboard.win_v,
            calculator_key: appearance.defaults.calculator_key,
        }
    }

    fn default_config_path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("MakoShell").join("dock.json")
    }


    fn diag_log(msg: &str) {
        #[cfg(debug_assertions)]
        eprintln!("[mako-shell] {msg}");

        logs::write(Log::Shell, format!("[{}] {msg}\n", now_epoch_ms()));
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
                            let line = format!(
                                "[{}] sentinel: UI heartbeat stalled for {} ms\n",
                                now_epoch_ms(),
                                elapsed
                            );
                            logs::write(Log::Sentinel, line);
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
        /// Since the last tick: how long the other events took, and the longest with its name.
        busy: Duration,
        longest: (Duration, String),
        /// What the longest gap went on.
        blame: String,
        shown: ShownFrames,
    }

    /// What of an animation reached the screen, by the swap chain's own account.
    #[derive(Debug, Default, PartialEq)]
    struct ShownFrames {
        last: Option<(u32, u32)>,
        /// `last` is of this animation, and not what the screen showed before it.
        begun: bool,
        frames: u32,
        refreshes: u32,
        /// The most refreshes one frame stayed up.
        longest: u32,
    }

    impl ShownFrames {
        /// The last present shown, and the refresh it was shown at.
        fn saw(&mut self, (present, refresh): (u32, u32)) {
            if let Some((last, at)) = self.last {
                let presents = present.wrapping_sub(last);
                if presents == 0 {
                    return;
                }
                if std::mem::replace(&mut self.begun, true) {
                    // Several may have come between two looks: no more than one a refresh is seen.
                    let refreshes = refresh.wrapping_sub(at);
                    let seen = presents.min(refreshes);
                    self.frames += seen;
                    self.refreshes += refreshes;
                    self.longest = self.longest.max(refreshes - seen + 1);
                }
            }
            self.last = Some((present, refresh));
        }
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
                busy: Duration::ZERO,
                longest: (Duration::ZERO, String::new()),
                blame: String::new(),
                shown: ShownFrames::default(),
            }
        }

        fn start(&mut self, now: Instant) {
            self.burst_start = Some(now);
            self.last_frame = Some(now);
            self.frames = 0;
            self.total_work_us = 0;
            self.max_work_us = 0;
            self.max_gap_ms = 0.0;
            self.busy = Duration::ZERO;
            self.longest = (Duration::ZERO, String::new());
            self.blame.clear();
            self.shown = ShownFrames::default();
        }

        /// Another event took `took` of the thread the frames are drawn on.
        fn event(&mut self, name: &str, took: Duration) {
            if self.burst_start.is_none() {
                return;
            }
            self.busy += took;
            if took > self.longest.0 {
                self.longest = (took, name.to_owned());
            }
        }

        fn record(&mut self, now: Instant, work_us: u64, clock: Option<TickClock>) {
            if let Some(prev) = self.last_frame {
                let gap_ms = (now - prev).as_secs_f32() * 1000.0;
                if tracing() {
                    trace_dock_frame(format_args!(
                        "dock frame={} gap={gap_ms:.2}ms work={work_us}us busy={}us longest={}us {}",
                        self.frames,
                        self.busy.as_micros(),
                        self.longest.0.as_micros(),
                        self.longest.1,
                    ));
                }
                if gap_ms > self.max_gap_ms {
                    self.max_gap_ms = gap_ms;
                    let ms = |d: Duration| d.as_secs_f32() * 1000.0;
                    let (refresh, queued) = clock.map_or((0.0, 0.0), |c| {
                        (ms(c.refresh_gap), ms(now.saturating_duration_since(c.posted)))
                    });
                    self.blame = format!(
                        "frame={} clock={refresh:.1} queued={queued:.1} busy={:.1} longest={:.1} {}",
                        self.frames,
                        ms(self.busy),
                        ms(self.longest.0),
                        self.longest.1
                    );
                }
            }
            self.busy = Duration::ZERO;
            self.longest = (Duration::ZERO, String::new());
            self.last_frame = Some(now);
            self.frames += 1;
            self.total_work_us += work_us;
            self.max_work_us = self.max_work_us.max(work_us);
        }

        fn finish(&mut self, gpu_icons: bool, unshown: u32) {
            if let Some(start) = self.burst_start.take()
                && self.frames >= 6
            {
                let elapsed = start.elapsed().as_secs_f64().max(1e-6);
                let fps = f64::from(self.frames) / elapsed;
                let avg_ms = (self.total_work_us as f64 / f64::from(self.frames)) / 1000.0;
                let max_ms = self.max_work_us as f64 / 1000.0;
                let line = format!(
                    "dock_telemetry: gpu_icons={gpu_icons} frames={} fps={fps:.1} avg={avg_ms:.2}ms max={max_ms:.2}ms unshown={unshown} shown={}/{} held={} max_gap={:.2}ms ({})",
                    self.frames, self.shown.frames, self.shown.refreshes, self.shown.longest, self.max_gap_ms, self.blame
                );
                note_dock_frames(&line);
                diag_log(&line);
            }
            self.last_frame = None;
            self.frames = 0;
        }
    }

    enum DeferredTopBarModal {
        Item {
            monitor_idx: usize,
            item_id: TopBarItemId,
            secondary_click: bool,
        },
        Spotlight,
        Emojis,
        Clipboard,
        /// Out of the Dock on this display, or on the one the pointer is on.
        Launcher(Option<ScreenRect>),
        Welcome,
        /// Whether tools may control this Mako, which is an administrator.
        AllowTools,
    }

    /// Whether an animation tick renders the Dock: it moves, it moved on the last tick (the
    /// settled frame), or something woke the Dock itself.
    fn dock_needs_frame(dock_moving: bool, dock_was_moving: bool, dock_frame_owed: bool) -> bool {
        dock_moving || dock_was_moving || dock_frame_owed
    }

    /// What a minimized window's tile was drawn from (`DockApp::ensure_tile_icon`).
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct TileSource {
        /// The generation of the window's picture, `0` with none.
        picture: u64,
        /// The generation of its app's icon, `0` with none.
        badge: u64,
        size: u32,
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
        battery: BatteryStatus,
        network: NetworkStatus,
        now_playing_media: MediaPlaybackState,
        /// Battery, network and Spotlight data for the top menu bar (main Dock only).
        status_worker: Option<SystemStatusWorker>,
        /// Saved normalized keys of System Tray apps pinned onto the top menu bar.
        pinned_tray_keys: Vec<String>,
        /// Shared mailbox for live pin/snapshot updates coming from the Tray popover.
        tray_sync_slot: TraySyncSlot,
        /// Event-driven off-thread tray refresher (0% CPU at idle, main Dock only).
        tray_refresher: Option<AsyncTrayRefresher>,
        window_settle: WindowTopSettleAnimator,
        pending_modal: Option<DeferredTopBarModal>,
        spotlight_hotkey: Option<SpotlightHotkeyGuard>,
        tracker: Win32WindowTracker,
        /// Where this Dock's icons are, for the window animations (the main Dock's, or this
        /// display's among the others).
        icon_targets: DockIconTargets,
        icons: Win32IconProvider,
        icon_keys: Vec<String>,
        icon_key_hashes: Vec<u64>,
        utility_icon_keys: Vec<String>,
        utility_icon_hashes: Vec<u64>,
        /// Icons of apps that just closed, kept (by app id) while they shrink out of the row.
        leaving_icons: HashMap<String, (u64, IconBitmap, u64)>,
        /// What each minimized window's tile was drawn from, to draw it again when that changes.
        tile_sources: HashMap<WindowId, TileSource>,
        /// The tiles of windows still going into the Dock (or whose pictures are on their way):
        /// unseen until they land, then faded in.
        tiles_unseen: HashSet<WindowId>,
        /// As of which of `site_apps::changes` this Dock has the sites' apps.
        site_apps_seen: u32,
        stack_previews: AsyncStackPreviewBuilder,
        picked_stack_folder: Arc<Mutex<Option<PathBuf>>>,
        menu_app_id: Option<String>,
        menu_stack_id: Option<String>,
        is_hovering: bool,
        is_animating: bool,
        /// Something woke the Dock itself (not only the menu bar or a window settle): the next
        /// tick renders it even if its springs are already at rest.
        dock_frame_owed: bool,
        /// The Dock moved on the last tick, so the tick after it lands the settled frame.
        dock_was_moving: bool,
        hit_region_mode: HitRegionMode,
        anim_telemetry: DockAnimTelemetry,
        /// Every window open now, on every display (`my_windows` keeps the ones shown here).
        windows: Arc<Vec<WindowInfo>>,
        /// Automatically hide and show the Dock (`shell_core::dock_visibility`).
        visibility: DockVisibility,
        /// What a tool has it do meanwhile (`mako-ctl dock`).
        hold: DockHold,
        /// What `mako-ctl status` says of this Dock.
        word: DockWord,
        slide: DockSlide,
        /// Where `visibility` counts time from.
        clock: Instant,
        edge: Option<EdgeTrigger>,
        _cover_watch: CoverWatch,
        /// A window lies over the Dock (only looked for with `DockHideMode::WhenCovered`).
        covered: bool,
        /// The window filling the Dock's display full screen.
        full_screen: Option<isize>,
        /// The pointer rests on the edge strip.
        at_edge: bool,
        /// When the hide rule last asked to be woken (`VisibilityState::wake_at`).
        visibility_wake: Option<Duration>,
        /// When the pointer reached the edge of this hidden Dock: the log says how long it then
        /// took to come back.
        reveal_trace: Option<Instant>,
        /// How far off its edge the drawn Dock is from where it rests, in canvas pixels (`0` in place).
        slide_px: f32,
        /// The bubble with the name of the icon the pointer is on, from the first time it is.
        names: Option<DockNameService>,
        /// Signed `(dx, dy)` shift applied by the current hide slide.
        slide_offset: (f32, f32),
        /// Kept up by the launcher until now.
        came_for_launcher: bool,
        /// A button is held down on the Dock.
        pressed: bool,
        /// The icon was pressed with the launcher open over the apps: a click there goes to the
        /// app, even when it is the one right behind the launcher.
        over_launcher: bool,
        /// The same, noted before the press takes the foreground from the launcher.
        pressing_over_launcher: Cell<bool>,
        /// An external OLE file drag is currently hovering over the Dock (keeps auto-hide open).
        external_drag_over: bool,
        /// App id of the icon pressed on `LeftPress`, kept stable if windows change before drag.
        pressed_app_id: Option<String>,
        /// Stack id pressed on `LeftPress`, kept stable if utilities change before drag.
        pressed_stack_id: Option<String>,
        /// The Dock's glass at rest (not magnified, not slid away), on screen: what a window
        /// must lie over to cover it.
        rest_glass: ScreenRect,
        appbar: Win32AppBarHost,
        last_tick: Instant,
        started_at: Instant,
        hit_mask: Vec<u32>,
        frame_buf: Vec<u32>,
        /// The main Dock's services, or the way to them. Last, so the Dock's own strip is given
        /// back before the taskbar comes back.
        role: DockRole,
    }

    /// What a Dock on another display hears from the main Dock.
    enum DockNote {
        /// Every window open now (each Dock keeps the ones it shows).
        Windows(Arc<Vec<WindowInfo>>),
        Appearance {
            /// Boxed: the settings are large next to the other notes.
            appearance: Box<Appearance>,
            os_dark: bool,
        },
        /// The apps kept in the Dock changed, on whichever display.
        Pinned(Vec<PinnedApp>),
        /// The pinned folder Stacks changed, on whichever display.
        Stacks(Vec<PinnedStack>),
        /// The system Recycle Bin state changed on the main monitor.
        TrashState { is_full: bool, item_count: u64 },
        ReplaceTaskbar(bool),
        /// Shown or hidden for a tool, or as Settings say again.
        Hold(DockHold),
        Quit,
    }

    /// What a Dock on another display asks of the main Dock, which runs the window animations,
    /// saves the settings and runs the shell.
    // One at a time is taken from the queue and gone: not worth a box.
    #[allow(clippy::large_enum_variant)]
    enum DockRequest {
        /// Its window is up: notes can wake it from now on.
        Started {
            device: String,
            wake: DockWakeHandle,
            /// What its glass is drawn from: the menu bar of its display shares it.
            capture: Option<CaptureSource>,
        },
        /// Its window closed.
        Gone(String),
        Restore {
            win: WindowId,
            icon: ScreenRect,
            trace: DockLaunchTrace,
        },
        Minimize {
            win: WindowId,
            icon: ScreenRect,
        },
        Activate {
            win: WindowId,
            trace: DockLaunchTrace,
        },
        Close(WindowId),
        Pinned(Vec<PinnedApp>),
        Stacks(Vec<PinnedStack>),
        EmptyTrash,
        TrashFiles(Vec<PathBuf>),
        Appearance(Appearance),
        ToggleReplaceTaskbar,
        /// Opens the launcher out of the Dock on this display.
        Launcher(ScreenRect),
        /// Mission Control, App Exposé or the Desktop corner, from this display's Dock.
        Mission(MissionRequest),
        Exit,
    }

    /// The services the shell runs once, held by the Dock on the main display.
    struct MainServices {
        window_animator: WindowAnimator,
        /// Rings the Calendar's alarms, timers and event alerts, the app open or not.
        alerts: Option<AlertService>,
        /// Floating Liquid Glass System HUD (Volume, Mute, Brightness) with 0% idle CPU/GPU.
        hud: Option<SystemHudService>,
        /// The island at the top of the display, while on in Settings.
        island: Option<IslandService>,
        /// Floating Liquid Glass `Alt+Tab` Window Switcher with 0% idle CPU/GPU.
        switcher: Option<WindowSwitcherService>,
        /// Actions emitted by the Window Switcher thread for the Dock's Genie/focus pipeline.
        switcher_actions: Receiver<SwitcherAction>,
        /// Mission Control, App Exposé and the hot corners (closed, nothing runs).
        mission_control: Option<MissionControlService>,
        /// What they ask of the Dock: a window brought forward, the launcher.
        mission_actions: Receiver<MissionAction>,
        /// The traffic lights on the left of other apps' windows, while on in Settings.
        title_strips: Option<TitleStripService>,
        /// What they ask to be minimized or closed, and how a new one asks.
        strip_actions: Receiver<TitleStripAction>,
        strip_tx: Sender<TitleStripAction>,
        /// Global `Ctrl+Alt+...` window tiling hotkeys (RAII, unregistered live when disabled).
        tiling_hotkeys: Option<TilingHotkeysGuard>,
        /// Unified low-level hook for lone `Win` (Launcher), `Win+E` (Finder), and
        /// `Ctrl+Shift+Esc` (Activity Monitor).
        system_shortcuts: Option<SystemShortcuts>,
        /// Pre-tile bounds history for `TileAction::Restore`.
        tile_history: TileHistory,
        /// Event-driven off-thread Windows Recycle Bin monitor (`0%` idle CPU).
        trash_monitor: Option<AsyncTrashMonitor>,
        /// Event-driven Win32 clipboard history listener for Spotlight (`0%` idle CPU).
        clipboard: Option<ClipboardHistoryService>,
        /// Zero-polling WinRT SMTC media watcher for the top menu bar Now Playing pill.
        media_watch: Option<MediaWatcher>,
        /// Dynamic Light/Dark wallpaper preferences (Settings -> Wallpaper).
        dynamic_wallpaper: bool,
        light_wallpaper: Option<String>,
        dark_wallpaper: Option<String>,
        onboarding_completed: bool,
        // Drop order matters: 1) unhook WinEvent callbacks, 2) stop/join AsyncWindowTracker,
        // 3) restore Windows taskbar synchronously so no worker can re-hide it during exit.
        win_hooks: Option<WinEventHookGuard>,
        window_sync: Option<AsyncWindowTracker>,
        /// The Docks on the other displays (`Show Dock on: All Displays`).
        others: Vec<OtherDock>,
        /// The captures behind the glass of every display (`sync_glass_captures`).
        glass_captures: GlassCaptures,
        taskbar: TaskbarReplacementGuard,
        menu_styler: Win32MenuStylerGuard,
        ipc_rx: Receiver<FinderMessage>,
        /// `Settings → General → Let tools control Mako`.
        tool_control: bool,
        /// Answers `mako-ctl`, while that is on and the user said yes to an administrator.
        control: Option<ControlServer>,
        control_rx: Receiver<ControlRequest>,
        /// The graphics card was lost and is back: how many Makos in a row lost it, or `None` when
        /// that is too many for another one.
        card_lost: Receiver<Option<usize>>,
        control_tx: Sender<ControlRequest>,
        /// What the other Docks ask, and the sender each new one gets.
        requests: Receiver<DockRequest>,
        request_tx: Sender<DockRequest>,
        /// Wakes this Dock's loop for a request.
        wake: DockWakeHandle,
        sentinel: SentinelGuard,
        run_as_admin: bool,
        smoke_test_ms: Option<u64>,
        /// Window shadows are off while the shell runs; dropping this puts them back.
        window_shadows: Option<WindowShadowGuard>,
        /// Runs `mako-desktop.exe` while Settings -> Desktop is on.
        desktop: Option<DesktopService>,
    }

    /// A Dock on another display, as the main Dock knows it.
    struct OtherDock {
        device: String,
        notes: Sender<DockNote>,
        /// Known once its window is up (`DockRequest::Started`).
        wake: Option<DockWakeHandle>,
        /// What its glass is drawn from, known with `wake`.
        capture: Option<CaptureSource>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl MainServices {
        /// `mako-ctl` is answered from now on.
        fn let_tools_in(&mut self) {
            if self.control.is_none() {
                self.control = ControlServer::start(self.control_tx.clone(), self.wake);
            }
        }

        /// And no longer. One still waiting to be told is told, or the pipe would wait for this
        /// thread as this thread waits for the pipe.
        fn keep_tools_out(&mut self) {
            for request in self.control_rx.try_iter() {
                request.answer(ControlReply::Refused { why: Refusal::Unavailable });
            }
            self.control = None;
        }

        /// The island as Settings has it, and what it takes over: the volume and music panels, and
        /// the clipboard's listener.
        fn sync_island(&mut self, look: AlertLook, capture: Option<CaptureSource>) {
            let (prefs, dock) = (look.appearance.island, look.appearance.dock);
            if let Some(clipboard) = &self.clipboard {
                let spotlight = look.appearance.menu_bar.spotlight_clipboard_history;
                clipboard.set_enabled(spotlight || prefs.has(IslandModule::Clipboard));
            }
            match &self.island {
                Some(island) if prefs.enabled => island.set_look(look),
                None if prefs.enabled => {
                    let copies = self.clipboard.as_ref().map(ClipboardHistoryService::feed);
                    self.island = IslandService::start(look, capture, copies);
                }
                _ => self.island = None,
            }
            if let Some(hud) = &self.hud {
                let island = self.island.as_ref().map(IslandService::handle);
                let shows = |module| island.is_some() && prefs.has(module);
                hud.set_enabled(dock.show_system_hud || shows(IslandModule::Levels));
                hud.set_media_enabled(dock.show_media_hud && !shows(IslandModule::Music));
                hud.set_island(island.filter(|_| prefs.has(IslandModule::Levels)));
            }
        }

        /// The Dock on the display at `screen`, if one other than the main one is there.
        fn other_dock_at(
            &self,
            displays: &[DisplayInfo],
            screen: ScreenRect,
        ) -> Option<&OtherDock> {
            let display = displays
                .iter()
                .find(|display| display.metrics.screen_rect == screen)?;
            self.others
                .iter()
                .find(|dock| dock.device == display.device)
        }
    }

    impl OtherDock {
        fn tell(&self, note: DockNote) {
            if self.notes.send(note).is_ok()
                && let Some(wake) = self.wake
            {
                wake.wake();
            }
        }

        fn running(&self) -> bool {
            self.thread
                .as_ref()
                .is_some_and(|thread| !thread.is_finished())
        }
    }

    /// Where a menu bar's glass gets the desktop behind it.
    #[derive(Debug, PartialEq)]
    enum BarCapture<S> {
        /// From the Dock on the same display, so there is one capture for both.
        Share(S),
        /// That Dock is still starting: from it, once it is up.
        Wait,
        /// From one of its own.
        Own,
    }

    /// `dock`: the Dock on the bar's display, if there is one: whether it is up, and its capture.
    fn bar_capture<S>(dock: Option<(bool, Option<S>)>) -> BarCapture<S> {
        match dock {
            Some((_, Some(capture))) => BarCapture::Share(capture),
            Some((false, None)) => BarCapture::Wait,
            Some((true, None)) | None => BarCapture::Own,
        }
    }

    /// How a Dock on another display reaches the main one.
    struct MainLink {
        device: String,
        notes: Receiver<DockNote>,
        requests: Sender<DockRequest>,
        main_wake: DockWakeHandle,
        /// The clipboard history, which there is one of.
        clips: Option<Clips>,
    }

    impl MainLink {
        fn ask(&self, request: DockRequest) {
            if self.requests.send(request).is_ok() {
                self.main_wake.wake();
            }
        }
    }

    enum DockRole {
        /// The Dock on the main display, with the services the shell has once.
        Main(Box<MainServices>),
        /// A Dock on another display (its own thread).
        Other(MainLink),
    }

    /// What a Dock is built from.
    struct DockParts {
        shell_pid: u32,
        config_path: PathBuf,
        reserve_appbar: bool,
        replace_taskbar: bool,
        theme: DockTheme,
        appearance: Appearance,
        os_dark: bool,
        monitor: MonitorMetrics,
        rect: ScreenRect,
        model: DockModel,
        windows: Arc<Vec<WindowInfo>>,
        icon_targets: DockIconTargets,
        appbar: Win32AppBarHost,
    }

    /// The Dock's look for these settings.
    fn strip_look(appearance: Appearance, os_dark: bool) -> TitleStripLook {
        TitleStripLook {
            dark: appearance.interface.dark(os_dark),
            accent: appearance.accent,
        }
    }

    fn dock_theme(appearance: Appearance, os_dark: bool) -> DockTheme {
        DockTheme::from_appearance(appearance, os_dark)
    }

    /// The size of a Dock window: room for the largest Dock Settings offers (see
    /// `DockApp::canvas_theme`), utilities, both separators, and a few more apps.
    fn dock_canvas(
        items: usize,
        utilities: usize,
        theme: &DockTheme,
        monitor: MonitorMetrics,
        position: DockPosition,
    ) -> (u32, u32) {
        let max_extent = if position.is_vertical() {
            monitor.work_area.height.max(240) as u32
        } else {
            monitor.screen_rect.width.max(220) as u32
        };
        DockUiState::required_canvas_size_for_position(
            items + DockApp::CANVAS_HEADROOM_ITEMS,
            utilities,
            2,
            &largest(theme),
            max_extent,
            position,
        )
    }

    /// `theme` with the largest icons and magnification Settings offers, as far from its edge as it
    /// can be set.
    fn largest(theme: &DockTheme) -> DockTheme {
        DockTheme {
            edge_gap: shell_core::DockPreferences::MAX_EDGE_GAP,
            ..theme.clone().with_overrides(
                shell_core::DockPreferences::MAX_ICON_SIZE,
                shell_core::DockPreferences::MAX_MAGNIFICATION,
            )
        }
    }

    impl DockApp {
        fn new(window: &LayeredDockWindow, parts: DockParts, role: DockRole) -> Self {
            let DockParts {
                shell_pid,
                config_path,
                reserve_appbar,
                replace_taskbar,
                theme,
                appearance,
                os_dark,
                monitor,
                rect,
                model,
                windows,
                icon_targets,
                appbar,
            } = parts;
            // Settle the springs so the very first frame is crisp and idle.
            let mut ui = DockUiState::new();
            ui.set_position(appearance.dock.position);
            ui.set_reduced_motion(
                appearance.reduce_motion || platform_windows::system_prefers_reduced_motion(),
            );
            ui.set_utilities(model.utilities());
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
            let scene = ui.build_scene(
                model.items(),
                model.pinned_count(),
                model.has_separator(),
                &theme,
                canvas_size,
            );
            let pixel_count = if window.has_gpu_glass() {
                0
            } else {
                (rect.width as usize) * (rect.height as usize)
            };
            let mut icons = Win32IconProvider::new();
            icons.attach_async_loader(window.hwnd());
            let stack_previews = AsyncStackPreviewBuilder::start(window.hwnd());
            stack_previews.request_for_stacks(model.stacks());
            Self {
                shell_pid,
                config_path,
                reserve_appbar,
                replace_taskbar,
                theme,
                appearance,
                os_dark,
                settings_save_after: None,
                monitor,
                window_rect: rect,
                model,
                ui,
                scene,
                // The top menu bar belongs to the main Dock, which sets it up after this.
                menu_bar_cfg: MenuBarConfig {
                    enabled: false,
                    ..MenuBarConfig::default()
                },
                system_lang: Language::default(),
                system_24h: false,
                monitors: Vec::new(),
                top_bar: if matches!(role, DockRole::Main(_)) {
                    TopMenuBarHost::new()
                } else {
                    TopMenuBarHost::empty()
                },
                battery: BatteryStatus::default(),
                network: NetworkStatus::default(),
                now_playing_media: MediaPlaybackState::default(),
                status_worker: None,
                pinned_tray_keys: Vec::new(),
                tray_sync_slot: Arc::new(Mutex::new(None)),
                tray_refresher: None,
                window_settle: WindowTopSettleAnimator::new(),
                pending_modal: None,
                spotlight_hotkey: None,
                tracker: Win32WindowTracker,
                icon_targets,
                icons,
                icon_keys: Vec::with_capacity(16),
                icon_key_hashes: Vec::with_capacity(16),
                utility_icon_keys: Vec::with_capacity(4),
                utility_icon_hashes: Vec::with_capacity(4),
                leaving_icons: HashMap::new(),
                tile_sources: HashMap::new(),
                tiles_unseen: HashSet::new(),
                site_apps_seen: site_apps::changes(),
                stack_previews,
                picked_stack_folder: Arc::new(Mutex::new(None)),
                menu_app_id: None,
                menu_stack_id: None,
                is_hovering: false,
                is_animating: false,
                dock_frame_owed: false,
                dock_was_moving: false,
                hit_region_mode: HitRegionMode::Unset,
                anim_telemetry: DockAnimTelemetry::new(),
                windows,
                visibility: DockVisibility::new(),
                slide: DockSlide::shown(),
                clock: Instant::now(),
                edge: EdgeTrigger::new(window.hwnd()),
                _cover_watch: CoverWatch::install(window.hwnd()),
                covered: false,
                full_screen: None,
                hold: DockHold::Auto,
                word: DockWord::new(),
                at_edge: false,
                visibility_wake: None,
                reveal_trace: None,
                slide_px: 0.0,
                names: None,
                slide_offset: (0.0, 0.0),
                came_for_launcher: false,
                pressed: false,
                over_launcher: false,
                pressing_over_launcher: Cell::new(false),
                external_drag_over: false,
                pressed_app_id: None,
                pressed_stack_id: None,
                rest_glass: ScreenRect::default(),
                appbar,
                last_tick: Instant::now(),
                started_at: Instant::now(),
                hit_mask: vec![0u32; pixel_count],
                frame_buf: vec![0u32; pixel_count],
                role,
            }
        }

        fn is_main(&self) -> bool {
            matches!(self.role, DockRole::Main(_))
        }

        /// This Dock's display, read now.
        fn read_monitor(&self) -> MonitorMetrics {
            match &self.role {
                DockRole::Main(_) => primary_monitor_metrics(),
                DockRole::Other(link) => display_metrics(&link.device).unwrap_or(self.monitor),
            }
        }

        /// Follows this Dock's display to where it is now.
        fn set_monitor(&mut self, monitor: MonitorMetrics) {
            if !self.is_main() && monitor.screen_rect != self.monitor.screen_rect {
                // The window animations look this Dock up by its display.
                self.icon_targets.remove_other(self.monitor.screen_rect);
            }
            self.monitor = monitor;
        }

        /// The windows this Dock lists: with a Dock on every display showing its own apps,
        /// those on this Dock's display; otherwise all of them.
        fn my_windows(&self) -> Vec<WindowInfo> {
            let dock = self.appearance.dock;
            if !filters_by_display(dock.displays, dock.apps_scope) {
                return self.windows.to_vec();
            }
            let here = self.monitor.screen_rect;
            self.windows
                .iter()
                .filter(|window| display_rect_of_window(window.id).is_none_or(|rect| rect == here))
                .cloned()
                .collect()
        }

        /// Lists the windows again (they changed, moved to another display, or which ones
        /// this Dock shows changed). Returns whether the row changed.
        fn refresh_windows(&mut self) -> bool {
            let windows = self.my_windows();
            let shell_pid = self.shell_pid;
            let recents_before = self.model.recent_apps().to_vec();
            let changed = self.update_model(|model| {
                let changed = model.sync_windows(&windows, shell_pid);
                // A site's app that was taken away while it ran is not a recent one.
                model.recent_site_apps_changed(site_apps::state_of, &windows, shell_pid) || changed
            });
            if self.is_main() && self.model.recent_apps() != recents_before.as_slice() {
                self.settings_save_after = Some(Instant::now() + Duration::from_millis(450));
            }
            changed
        }

        /// Sites' apps came, changed or went (`site_apps`): their names are read again, a new one
        /// is kept in the Dock, and one taken away leaves it. Returns whether the row changed.
        fn follow_site_apps(&mut self) -> bool {
            self.site_apps_seen = site_apps::changes();
            let renamed = self.refresh_windows();
            if !self.is_main() {
                return renamed;
            }
            let windows = self.my_windows();
            let shell_pid = self.shell_pid;
            let came = site_apps::take_new();
            let kept = self.update_model(|model| {
                model.site_apps_changed(came, site_apps::state_of, &windows, shell_pid)
            });
            if kept {
                self.pins_changed();
            }
            renamed || kept
        }

        /// Shows a new row: animates it and draws it.
        fn show_row_change(&mut self, window: &mut LayeredDockWindow) {
            if self.ui.is_animating() {
                self.wake_animation(window);
            }
            if !window.is_hidden() {
                self.render_and_present(window);
            }
        }

        /// With a Dock on every display, a click on an app brings up its window on this
        /// Dock's display first.
        fn window_here(&self, idx: usize, fallback: WindowId) -> WindowId {
            if self.appearance.dock.displays != DockDisplays::All {
                return fallback;
            }
            let here = self.monitor.screen_rect;
            let on_here = |win: WindowId| display_rect_of_window(win) == Some(here);
            if on_here(fallback) {
                return fallback;
            }
            self.model
                .items()
                .get(idx)
                .and_then(|item| item.windows.iter().copied().find(|&win| on_here(win)))
                .unwrap_or(fallback)
        }

        /// A minimized window pours back out of its icon. `false` when the main Dock could not
        /// animate it (the caller brings it up plainly); a Dock on another display hands it to
        /// the main Dock, which does that itself.
        fn try_restore(&mut self, win: WindowId, icon: ScreenRect, trace: DockLaunchTrace) -> bool {
            // Out of its tile, when it has one in this Dock.
            let icon = self.tile_screen_rect(win).unwrap_or(icon);
            self.restore_from(win, icon, trace)
        }

        /// `try_restore` out of `icon`, as it is.
        fn restore_from(&mut self, win: WindowId, icon: ScreenRect, trace: DockLaunchTrace) -> bool {
            match &mut self.role {
                DockRole::Main(main) => main
                    .window_animator
                    .try_start_dock_restore(win, icon, trace),
                DockRole::Other(link) => {
                    link.ask(DockRequest::Restore { win, icon, trace });
                    true
                }
            }
        }

        /// A window is sucked into this Dock and minimized: into the tile it is about to have, or
        /// its app's icon while windows minimize into it; `icon` when this Dock does not list it.
        fn minimize_into(&mut self, win: WindowId, icon: ScreenRect) {
            let icon = self.landing_rect(win).unwrap_or(icon);
            self.minimize_to(win, icon);
        }

        /// The same from elsewhere than a Dock: into that of the display the window is on, when it
        /// has one.
        fn minimize_into_its_dock(&mut self, win: WindowId, app_id: Option<&str>) {
            let icon = self
                .icon_targets
                .minimize_target(win, app_id)
                .unwrap_or_else(|| self.glass_screen_rect());
            self.minimize_to(win, icon);
        }

        /// `minimize_into` `icon`, as it is.
        fn minimize_to(&mut self, win: WindowId, icon: ScreenRect) {
            let tracker = self.tracker;
            match &mut self.role {
                DockRole::Main(main) => {
                    main.window_animator.start_dock_minimize(
                        win,
                        icon,
                        Box::new(move || tracker.minimize_window_async(win)),
                    );
                }
                DockRole::Other(link) => link.ask(DockRequest::Minimize { win, icon }),
            }
        }

        /// One app at a time: `win` was picked in the Dock (its tile, or its app's menu).
        fn window_picked_in_dock(&self, win: WindowId) {
            if let Some(picked) = self.windows.iter().find(|w| w.id == win) {
                platform_windows::window_rules::dock_clicked(
                    &picked.app_id,
                    false,
                    &self.windows,
                    self.shell_pid,
                );
            }
        }

        /// A window in a tile comes back out of it (or simply comes forward, when it was
        /// brought back some other way meanwhile).
        fn restore_tile_window(&mut self, win: WindowId) {
            self.window_picked_in_dock(win);
            let trace = DockLaunchTrace::begin();
            let fallback = self.glass_screen_rect();
            let animated = if self.tracker.is_window_minimized(win) {
                self.try_restore(win, fallback, trace)
            } else {
                self.try_activate(win, trace)
            };
            if !animated {
                self.tracker.activate_from_switcher(win, trace);
            }
        }

        /// A window behind others comes forward. `false` as `try_restore`.
        fn try_activate(&mut self, win: WindowId, trace: DockLaunchTrace) -> bool {
            match &mut self.role {
                DockRole::Main(main) => main.window_animator.try_start_dock_activate(win, trace),
                DockRole::Other(link) => {
                    link.ask(DockRequest::Activate { win, trace });
                    true
                }
            }
        }

        fn close_window(&mut self, win: WindowId) {
            let tracker = self.tracker;
            match &mut self.role {
                DockRole::Main(main) => main.window_animator.notify_dock_close(
                    win,
                    Box::new(move || {
                        let _ = tracker.close_window(win);
                    }),
                ),
                DockRole::Other(link) => link.ask(DockRequest::Close(win)),
            }
        }

        /// Opens the launcher out of this Dock, or sends it back when it is open.
        fn toggle_launcher(&mut self, window: &mut LayeredDockWindow) {
            if launcher_open() {
                close_launcher(true);
                return;
            }
            let here = self.monitor.screen_rect;
            match &self.role {
                DockRole::Main(_) => self.open_launcher(Some(here), window),
                DockRole::Other(link) => link.ask(DockRequest::Launcher(here)),
            }
        }

        /// The launcher's icon was taken out of the Dock or put back: Settings shows it.
        fn note_launcher_icon(&mut self) {
            let shown = self.model.pinned().iter().any(PinnedApp::is_launcher);
            if self.appearance.dock.launcher_icon != shown {
                self.appearance.dock.launcher_icon = shown;
                if self.is_main() {
                    spawn_notify_settings(self.appearance);
                }
            }
        }

        /// The kept apps changed in this Dock: saved, and the same in every Dock.
        fn pins_changed(&mut self) {
            self.note_launcher_icon();
            let pinned = self.model.pinned().to_vec();
            match &self.role {
                DockRole::Main(main) => {
                    self.save_config();
                    for other in &main.others {
                        other.tell(DockNote::Pinned(pinned.clone()));
                    }
                }
                DockRole::Other(link) => link.ask(DockRequest::Pinned(pinned)),
            }
        }

        /// Takes the kept apps another Dock changed.
        fn take_pinned(&mut self, pinned: Vec<PinnedApp>, window: &mut LayeredDockWindow) -> bool {
            let windows = self.my_windows();
            let shell_pid = self.shell_pid;
            let changed = self.update_model(|model| model.set_pinned(pinned, &windows, shell_pid));
            self.note_launcher_icon();
            if changed {
                self.show_row_change(window);
            }
            changed
        }

        /// The pinned folder Stacks changed in this Dock: saved, and synced to every Dock.
        fn stacks_changed(&mut self, window: &mut LayeredDockWindow) {
            let stacks = self.model.stacks().to_vec();
            self.ui.set_utilities(self.model.utilities());
            self.ensure_all_icons(true);
            self.stack_previews.request_for_stacks(&stacks);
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
            match &self.role {
                DockRole::Main(main) => {
                    self.save_config();
                    for other in &main.others {
                        other.tell(DockNote::Stacks(stacks.clone()));
                    }
                }
                DockRole::Other(link) => link.ask(DockRequest::Stacks(stacks)),
            }
            if !window.is_hidden() {
                if self.ui.is_animating() {
                    self.wake_animation(window);
                }
                self.render_and_present(window);
            }
        }

        /// Takes updated Stacks broadcast from another monitor's Dock.
        fn take_stacks(&mut self, stacks: Vec<PinnedStack>, window: &mut LayeredDockWindow) -> bool {
            if !self.model.set_stacks(stacks) {
                return false;
            }
            self.ui.set_utilities(self.model.utilities());
            self.ensure_all_icons(true);
            self.stack_previews.request_for_stacks(self.model.stacks());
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
            if !window.is_hidden() {
                if self.ui.is_animating() {
                    self.wake_animation(window);
                }
                self.render_and_present(window);
            }
            true
        }

        /// Starts a Dock on each display that should have one and stops the others (main Dock
        /// only).
        fn reconcile_other_docks(&mut self, window: &LayeredDockWindow) {
            let DockRole::Main(main) = &mut self.role else {
                return;
            };
            // A Dock whose thread ended (its window closed, or it could not start) is gone.
            main.others.retain(OtherDock::running);
            let all = displays();
            let wanted = extra_dock_displays(
                self.appearance.dock.displays,
                all.iter()
                    .map(|display| (display.device.as_str(), display.primary)),
            );
            let running: Vec<String> = main
                .others
                .iter()
                .map(|other| other.device.clone())
                .collect();
            let (start, stop) = reconcile_docks(&running, &wanted);
            for other in main
                .others
                .iter()
                .filter(|other| stop.contains(&other.device))
            {
                other.tell(DockNote::Quit);
            }
            main.others.retain(|other| !stop.contains(&other.device));
            for device in start {
                diag_log(&format!("starting a Dock on {device}"));
                let (notes_tx, notes_rx) = mpsc::channel();
                let seed = OtherSeed {
                    link: MainLink {
                        device: device.clone(),
                        notes: notes_rx,
                        requests: main.request_tx.clone(),
                        main_wake: main.wake,
                        clips: main.clipboard.as_ref().map(ClipboardHistoryService::clips),
                    },
                    appearance: self.appearance,
                    os_dark: self.os_dark,
                    replace_taskbar: self.replace_taskbar,
                    reserve_appbar: self.reserve_appbar,
                    model: self.model.clone(),
                    windows: Arc::clone(&self.windows),
                    icon_targets: self.icon_targets.clone(),
                    shell_pid: self.shell_pid,
                    config_path: self.config_path.clone(),
                };
                let thread = std::thread::Builder::new()
                    .name("mako-dock-display".to_string())
                    .spawn(move || {
                        if let Err(err) = run_other_dock(seed) {
                            diag_log(&format!("a Dock on another display failed: {err:#}"));
                        }
                    })
                    .ok();
                main.others.push(OtherDock {
                    device,
                    notes: notes_tx,
                    wake: None,
                    capture: None,
                    thread,
                });
            }
            self.sync_glass_captures(window, true);
        }

        /// Gives each menu bar the capture of its own display (main Dock only): the Dock's there,
        /// or one of its own, which is only started with `start` (without it the Docks are about
        /// to be looked over, and the display may be getting one).
        fn sync_glass_captures(&mut self, window: &LayeredDockWindow, start: bool) {
            let DockRole::Main(main) = &self.role else {
                return;
            };
            let displays = displays();
            for bar in &mut self.top_bar.bars {
                let screen = bar.monitor.metrics.screen_rect;
                let dock = if bar.monitor.is_primary {
                    Some((true, window.capture_source()))
                } else {
                    main.other_dock_at(&displays, screen)
                        .map(|dock| (dock.wake.is_some(), dock.capture.clone()))
                };
                match bar_capture(dock) {
                    BarCapture::Share(capture) => bar.share_capture(&capture),
                    BarCapture::Own if start => {
                        if let Some(ctx) = window.dcomp_ctx() {
                            bar.start_capture(ctx);
                        }
                    }
                    BarCapture::Own | BarCapture::Wait => {}
                }
            }
            let docks = main.others.iter().filter_map(|dock| dock.capture.clone());
            let bars = self.top_bar.bars.iter().filter_map(|bar| bar.own_capture());
            main.glass_captures.set(
                window
                    .capture_source()
                    .into_iter()
                    .chain(docks)
                    .chain(bars)
                    .collect(),
            );
            if let Some(switcher) = &main.switcher {
                let by_display = displays
                    .iter()
                    .filter_map(|display| {
                        let screen = display.metrics.screen_rect;
                        let bar = self
                            .top_bar
                            .bars
                            .iter()
                            .find(|bar| bar.monitor.metrics.screen_rect == screen)
                            .and_then(|bar| bar.capture_source());
                        let capture = bar.or_else(|| {
                            if display.primary {
                                window.capture_source()
                            } else {
                                main.other_dock_at(&displays, screen)?.capture.clone()
                            }
                        })?;
                        Some((screen, capture))
                    })
                    .collect();
                switcher.set_display_captures(by_display);
            }
        }

        /// The capture for the glass of a menu or panel opening on `monitor`: the one that display
        /// has, or one that goes with it.
        fn capture_for(
            &self,
            monitor: &MonitorEntry,
            window: &LayeredDockWindow,
        ) -> Option<CaptureSource> {
            let screen = monitor.metrics.screen_rect;
            let bar = self
                .top_bar
                .bars
                .iter()
                .find(|bar| bar.monitor.metrics.screen_rect == screen);
            if let Some(capture) = bar.and_then(|bar| bar.capture_source()) {
                return Some(capture);
            }
            if monitor.is_primary {
                return window.capture_source();
            }
            let DockRole::Main(main) = &self.role else {
                return None;
            };
            main.other_dock_at(&displays(), screen)
                .and_then(|dock| dock.capture.clone())
                .or_else(|| CaptureSource::start(window.dcomp_ctx()?))
        }

        /// The main Dock: what the other Docks asked for.
        fn handle_requests(&mut self, window: &mut LayeredDockWindow) {
            let requests: Vec<DockRequest> = match &self.role {
                DockRole::Main(main) => main.requests.try_iter().collect(),
                DockRole::Other(_) => return,
            };
            let tracker = self.tracker;
            for request in requests {
                match request {
                    DockRequest::Started {
                        device,
                        wake,
                        capture,
                    } => {
                        if let DockRole::Main(main) = &mut self.role
                            && let Some(other) =
                                main.others.iter_mut().find(|other| other.device == device)
                        {
                            other.wake = Some(wake);
                            other.capture = capture;
                            // Whatever it was told before its window was up.
                            wake.wake();
                        }
                        self.sync_glass_captures(window, true);
                    }
                    DockRequest::Gone(device) => {
                        if let DockRole::Main(main) = &mut self.role {
                            main.others.retain(|other| other.device != device);
                        }
                        self.sync_glass_captures(window, true);
                    }
                    DockRequest::Restore { win, icon, trace } => {
                        if !self.restore_from(win, icon, trace) {
                            tracker.focus_from_dock(win, trace);
                        }
                    }
                    DockRequest::Minimize { win, icon } => self.minimize_to(win, icon),
                    DockRequest::Activate { win, trace } => {
                        if !self.try_activate(win, trace) {
                            tracker.focus_from_dock(win, trace);
                        }
                    }
                    DockRequest::Close(win) => self.close_window(win),
                    DockRequest::Pinned(pinned) => {
                        self.take_pinned(pinned, window);
                        // Saved here and passed on to the other Docks (a no-op for the one
                        // that changed them).
                        self.pins_changed();
                    }
                    DockRequest::Stacks(stacks) => {
                        self.take_stacks(stacks, window);
                        self.stacks_changed(window);
                    }
                    DockRequest::EmptyTrash => self.empty_trash(window),
                    DockRequest::TrashFiles(paths) => self.trash_files(paths, window),
                    DockRequest::Appearance(appearance) => {
                        self.apply_appearance(appearance, window);
                        spawn_notify_settings(appearance);
                    }
                    DockRequest::ToggleReplaceTaskbar => self.toggle_replace_taskbar(window),
                    DockRequest::Launcher(display) => self.open_launcher(Some(display), window),
                    DockRequest::Mission(request) => self.mission_control(request),
                    DockRequest::Exit => self.shutdown_before_exit(window),
                }
            }
        }

        /// A Dock on another display: what the main Dock said.
        fn handle_notes(&mut self, window: &mut LayeredDockWindow) {
            let notes: Vec<DockNote> = match &self.role {
                DockRole::Other(link) => link.notes.try_iter().collect(),
                DockRole::Main(_) => return,
            };
            for note in notes {
                match note {
                    DockNote::Windows(windows) => {
                        self.windows = windows;
                        if self.refresh_windows() {
                            self.show_row_change(window);
                        }
                    }
                    DockNote::Appearance {
                        appearance,
                        os_dark,
                    } => {
                        self.os_dark = os_dark;
                        self.apply_appearance(*appearance, window);
                    }
                    DockNote::Pinned(pinned) => {
                        self.take_pinned(pinned, window);
                    }
                    DockNote::Stacks(stacks) => {
                        self.take_stacks(stacks, window);
                    }
                    DockNote::TrashState {
                        is_full,
                        item_count,
                    } => {
                        self.apply_trash_status(is_full, item_count, window);
                    }
                    DockNote::ReplaceTaskbar(replace) => {
                        if self.replace_taskbar != replace {
                            self.replace_taskbar = replace;
                            self.set_monitor(self.read_monitor());
                            self.refresh_geometry_and_buffers();
                            self.render_and_present(window);
                            self.update_visibility(window);
                        }
                    }
                    DockNote::Hold(hold) => {
                        self.hold = hold;
                        self.update_visibility(window);
                    }
                    DockNote::Quit => {
                        window.set_hidden(true);
                        window.request_quit();
                        return;
                    }
                }
            }
        }

        /// Mako runs as administrator from now on, or no longer: it starts anew for that, and it
        /// is the new one that asks for the user's consent.
        fn set_run_as_admin(&mut self, enabled: bool, window: &mut LayeredDockWindow) {
            let DockRole::Main(main) = &mut self.role else {
                return;
            };
            main.run_as_admin = enabled;
            self.save_config();
            if if enabled { can_elevate() } else { is_elevated() } {
                START_ANEW.store(true, Ordering::Release);
                self.shutdown_before_exit(window);
            }
        }

        /// Tools may control this Mako from now on, or no longer. One that is an administrator
        /// asks the user itself first: any program can say what Settings says.
        fn set_tool_control(&mut self, enabled: bool, window: &mut LayeredDockWindow) {
            let DockRole::Main(main) = &mut self.role else {
                return;
            };
            match consent::leave_now(enabled) {
                Leave::Given => main.let_tools_in(),
                Leave::Ask => {
                    self.pending_modal = Some(DeferredTopBarModal::AllowTools);
                    window.queue_top_bar_modal();
                    return;
                }
                Leave::Off => {
                    main.keep_tools_out();
                    consent::keep(false);
                    // One a tool opened has no key to let it go.
                    if let Some(switcher) = &main.switcher {
                        switcher.tool(SwitcherStep::Close, self.monitor);
                    }
                }
            }
            main.tool_control = enabled;
            if !enabled {
                self.hold_docks(DockHold::Auto, window);
            }
            self.save_config();
            spawn_tell_settings(SettingsMessage::ToolControlChanged { enabled });
        }

        /// Every Dock shown or hidden for a tool, or as Settings say again.
        fn hold_docks(&mut self, hold: DockHold, window: &mut LayeredDockWindow) {
            if let DockRole::Main(main) = &self.role {
                for other in &main.others {
                    other.tell(DockNote::Hold(hold));
                }
            }
            self.hold = hold;
            self.update_visibility(window);
        }

        /// What the user said when asked.
        fn tools_allowed(&mut self, yes: bool) {
            let DockRole::Main(main) = &mut self.role else {
                return;
            };
            let kept = consent::keep(yes);
            // Not kept, there is nothing to go by at the next start: they would be asked anew.
            let enabled = yes && kept;
            if enabled {
                main.let_tools_in();
            } else {
                main.keep_tools_out();
            }
            main.tool_control = enabled;
            self.save_config();
            spawn_tell_settings(SettingsMessage::ToolControlChanged { enabled });
        }

        /// The graphics driver was updated or reset. The Docks, the bars, the island, `Alt+Tab` and
        /// the window animations all drew with what went with it, so another Mako takes over.
        fn start_over(&mut self, losses: Option<usize>, window: &mut LayeredDockWindow) {
            if let Some(losses) = losses {
                diag_log("the graphics card was lost: starting anew");
                ANEW_LOSSES.store(losses, Ordering::Release);
                // Nobody asked for it: only one that had an administrator's rights asks for them.
                ANEW_WITHOUT_ADMIN.store(!is_elevated(), Ordering::Release);
                START_ANEW.store(true, Ordering::Release);
            } else {
                // Better Windows' own taskbar than a Dock that is not seen.
                diag_log("the graphics card was lost over and over: leaving");
            }
            self.shutdown_before_exit(window);
        }

        /// Does what `mako-ctl` asked (`shell_ipc::control`): no more than a click does.
        fn handle_control(&mut self, request: &ControlRequest, window: &mut LayeredDockWindow) {
            if request.is_late() {
                return;
            }
            if matches!(request.command, ControlCommand::Quit {} | ControlCommand::Restart { .. }) {
                // While there is someone to say it.
                request.answer(ControlReply::Done);
                if let ControlCommand::Restart { without_admin } = request.command {
                    ANEW_WITHOUT_ADMIN.store(without_admin, Ordering::Release);
                    START_ANEW.store(true, Ordering::Release);
                }
                self.shutdown_before_exit(window);
                return;
            }
            request.answer(match self.do_control(request.command, window) {
                Ok(()) => ControlReply::Done,
                Err(why) => ControlReply::Refused { why },
            });
        }

        fn do_control(
            &mut self,
            command: ControlCommand,
            window: &mut LayeredDockWindow,
        ) -> Result<(), Refusal> {
            let DockRole::Main(main) = &self.role else {
                return Err(Refusal::Unavailable);
            };
            // This Dock's display unless another is named: where the pointer is says nothing of a
            // tool.
            let display = |place: Option<u8>| match place {
                Some(place) => display_at(place).ok_or(Refusal::NoSuchDisplay),
                None => Ok(self.monitor.screen_rect),
            };
            match command {
                ControlCommand::MissionControl { open } => {
                    if main.mission_control.is_none() {
                        return Err(Refusal::Unavailable);
                    }
                    if open && launcher_open() {
                        close_launcher(false);
                    }
                    self.mission_control(if open {
                        MissionRequest::Open
                    } else {
                        MissionRequest::Close
                    });
                }
                ControlCommand::Launcher { open: true, display: place } => {
                    let on = display(place)?;
                    if !launcher_open() {
                        self.open_launcher(Some(on), window);
                    }
                }
                ControlCommand::Launcher { open: false, .. } => {
                    if launcher_open() {
                        close_launcher(true);
                    }
                }
                ControlCommand::Switcher { step, display: place } => {
                    let on = display(place)?;
                    let on = all_monitors_metrics()
                        .into_iter()
                        .map(|monitor| monitor.metrics)
                        .find(|monitor| monitor.screen_rect == on)
                        .ok_or(Refusal::NoSuchDisplay)?;
                    let switcher = main
                        .switcher
                        .as_ref()
                        .filter(|_| self.appearance.dock.show_window_switcher)
                        .ok_or(Refusal::Unavailable)?;
                    switcher.tool(step, on);
                }
                ControlCommand::Settings { open: true, page } => match page {
                    Some(page) => spawn_open_settings_page(page),
                    None => spawn_open_settings(),
                },
                ControlCommand::Settings { open: false, .. } => {
                    spawn_tell_settings(SettingsMessage::Close);
                }
                ControlCommand::Calculator { open: true } => {
                    spawn_open_calculator(CalculatorMessage::Focus);
                }
                ControlCommand::Calculator { open: false } => {
                    spawn_open_calculator(CalculatorMessage::Close);
                }
                ControlCommand::Window { action, hwnd } => {
                    self.control_window(action, WindowId(hwnd))?;
                }
                ControlCommand::Dock { hold } => self.hold_docks(hold, window),
                // Answered without the Dock, or before it comes to this.
                ControlCommand::Status {}
                | ControlCommand::Threads {}
                | ControlCommand::Trace { .. }
                | ControlCommand::Quit {}
                | ControlCommand::Restart { .. } => return Err(Refusal::Unavailable),
            }
            Ok(())
        }

        /// One of the windows the Dock lists, and no other: a tool names it by its number alone.
        fn control_window(&mut self, action: WindowAction, win: WindowId) -> Result<(), Refusal> {
            let mut listed = self.windows.iter();
            if !listed.any(|window| window.id == win && should_show_in_dock(window, self.shell_pid))
            {
                return Err(Refusal::NoSuchWindow);
            }
            let minimized = self.tracker.is_window_minimized(win);
            match action {
                WindowAction::Restore if !minimized => return Err(Refusal::NotMinimized),
                WindowAction::Activate | WindowAction::Restore => self.bring_forward(win),
                WindowAction::Minimize if minimized => {}
                WindowAction::Minimize => {
                    self.handle_strip_action(TitleStripAction::Minimize(win));
                }
            }
            Ok(())
        }

        /// What `mako-ctl status` says of this Dock from now on.
        fn say_state(&self) {
            self.word.say(DockState {
                display: self.monitor.screen_rect,
                main: self.is_main(),
                hidden: self.slide.is_hidden(),
                covered: self.covered,
                full_screen: self.full_screen.map(|window| window as u64),
                moving: self.is_animating,
                silent_ms: 0,
            });
        }

        /// The Dock replaces the taskbar, or stops (main Dock; the others follow).
        fn toggle_replace_taskbar(&mut self, window: &mut LayeredDockWindow) {
            let DockRole::Main(main) = &mut self.role else {
                if let DockRole::Other(link) = &self.role {
                    link.ask(DockRequest::ToggleReplaceTaskbar);
                }
                return;
            };
            self.replace_taskbar = !self.replace_taskbar;
            if self.replace_taskbar {
                main.taskbar.activate();
            } else {
                main.taskbar.restore();
            }
            for other in &main.others {
                other.tell(DockNote::ReplaceTaskbar(self.replace_taskbar));
            }
            self.monitor = primary_monitor_metrics();
            self.save_config();
            if !self.top_bar.is_empty() {
                self.top_bar.relayout_all(
                    self.resolved_lang(),
                    self.battery,
                    &self.menu_bar_cfg,
                    self.replace_taskbar,
                );
                self.top_bar
                    .present_all(&self.theme, self.battery, &self.network);
                if self.menu_bar_cfg.show_tray.is_visible(self.replace_taskbar)
                    && !self.pinned_tray_keys.is_empty()
                    && let Some(refresher) = &mut self.tray_refresher
                {
                    refresher.request_refresh(&self.pinned_tray_keys, true);
                }
            }
            self.refresh_geometry_and_buffers();
            self.render_and_present(window);
        }

        fn is_finder(item: &shell_core::DockItem) -> bool {
            item.app_id.eq_ignore_ascii_case("mako-finder")
                || item.exec.eq_ignore_ascii_case("mako-finder.exe")
        }

        /// How far from its edge the window has the Dock at its default distance. It stays put
        /// however far that is set: the Dock moves in it (`DockTheme::raised`).
        const WINDOW_MARGIN: i32 = shell_core::DockPreferences::EDGE_GAP as i32;

        fn compute_window_rect(
            anchor: ScreenRect,
            canvas_w: u32,
            canvas_h: u32,
            position: DockPosition,
        ) -> ScreenRect {
            match position {
                DockPosition::Bottom => {
                    let w = (canvas_w as i32).min(anchor.width.max(220));
                    let h = canvas_h as i32;
                    let x = anchor.x + (anchor.width - w) / 2;
                    let y = anchor.bottom() - h + DOCK_SHADOW_PAD_BOTTOM as i32
                        - Self::WINDOW_MARGIN;
                    ScreenRect::new(x, y.max(anchor.y), w, h)
                }
                DockPosition::Left => {
                    let w = (canvas_w as i32).min(anchor.width.max(176));
                    let h = (canvas_h as i32).min(anchor.height.max(220));
                    let x = anchor.x - DOCK_SHADOW_PAD_BOTTOM as i32 + Self::WINDOW_MARGIN;
                    let y = anchor.y + (anchor.height - h) / 2;
                    ScreenRect::new(x.max(anchor.x - DOCK_SHADOW_PAD_BOTTOM as i32), y.max(anchor.y), w, h)
                }
                DockPosition::Right => {
                    let w = (canvas_w as i32).min(anchor.width.max(176));
                    let h = (canvas_h as i32).min(anchor.height.max(220));
                    let x = anchor.right() - w + DOCK_SHADOW_PAD_BOTTOM as i32
                        - Self::WINDOW_MARGIN;
                    let y = anchor.y + (anchor.height - h) / 2;
                    ScreenRect::new(x, y.max(anchor.y), w, h)
                }
            }
        }

        /// Room for this many more icons (and the separator) is kept in the Dock window, so
        /// apps opening and closing animate inside it instead of resizing and re-centring the
        /// window mid-animation (which shows as a one-frame jump of the whole Dock).
        const CANVAS_HEADROOM_ITEMS: usize = 4;

        /// The theme the window is sized for: the largest icons and magnification Settings
        /// offers, so changing either there redraws the Dock in place instead of resizing and
        /// re-centring its window (which flashed it and moved it around).
        fn canvas_theme(&self) -> DockTheme {
            largest(&self.theme)
        }

        fn dock_position(&self) -> DockPosition {
            self.appearance.dock.position
        }

        fn refresh_geometry_and_buffers(&mut self) {
            let pos = self.dock_position();
            let max_extent = if pos.is_vertical() {
                self.monitor.work_area.height.max(240) as u32
            } else {
                self.monitor.screen_rect.width.max(220) as u32
            };
            let (cw, ch) = DockUiState::required_canvas_size_for_position(
                self.model.items().len() + Self::CANVAS_HEADROOM_ITEMS,
                self.model.utilities().len(),
                2,
                &self.canvas_theme(),
                max_extent,
                pos,
            );
            self.apply_canvas(cw, ch);
        }

        /// After apps open or close: keep the window as it is while the row still fits, and
        /// only grow it (with fresh headroom) when it no longer does.
        fn refresh_geometry_for_item_change(&mut self) {
            let pos = self.dock_position();
            let separators = usize::from(self.model.has_separator())
                + usize::from(self.model.has_utility_separator());
            let max_extent = if pos.is_vertical() {
                self.monitor.work_area.height.max(240) as u32
            } else {
                self.monitor.screen_rect.width.max(220) as u32
            };
            let (need_w, need_h) = DockUiState::required_canvas_size_for_position(
                self.model.items().len(),
                self.model.utilities().len(),
                separators,
                &self.canvas_theme(),
                max_extent,
                pos,
            );
            let current = self.window_rect;
            let fits = if pos.is_vertical() {
                need_w as i32 == current.width
                    && (need_h as i32 <= current.height
                        || current.height >= self.monitor.work_area.height)
            } else {
                need_h as i32 == current.height
                    && (need_w as i32 <= current.width
                        || current.width >= self.monitor.screen_rect.width)
            };
            if fits {
                self.hit_region_mode = HitRegionMode::Unset;
            } else {
                self.refresh_geometry_and_buffers();
            }
        }

        /// The rectangle the Dock sits against (`shell_core::dock_anchor_for`).
        fn anchor(&self) -> ScreenRect {
            dock_anchor_for(
                self.monitor,
                self.replace_taskbar,
                self.appbar.reserved(),
                self.dock_position(),
            )
        }

        fn apply_canvas(&mut self, cw: u32, ch: u32) {
            self.window_rect =
                Self::compute_window_rect(self.anchor(), cw, ch, self.dock_position());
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
            self.utility_icon_keys.clear();
            self.utility_icon_hashes.clear();
            // Sized for the largest Dock, so a new icon size never reloads (and blanks) them.
            let desired_icon_px =
                (shell_core::DockPreferences::MAX_ICON_SIZE * self.monitor.dpi_scale * 1.75)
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
            let receiving = self.icon_targets.receiving(self.monitor.screen_rect);
            let utilities = self.model.utilities().to_vec();
            for util in &utilities {
                let key = match &util.kind {
                    DockUtilityKind::Stack(stack) => self.icons.ensure_stack_icon(
                        &stack.id,
                        stack.display_as,
                        desired_icon_px,
                    ),
                    DockUtilityKind::Trash { is_full, .. } => {
                        self.icons.ensure_trash_icon(*is_full, desired_icon_px)
                    }
                    DockUtilityKind::Minimized { window, app_id } => {
                        self.ensure_tile_icon(*window, app_id, desired_icon_px, receiving)
                    }
                };
                self.utility_icon_hashes.push(hash_icon_key(&key));
                self.utility_icon_keys.push(key);
            }
            let retained: Vec<String> = self
                .icon_keys
                .iter()
                .chain(self.utility_icon_keys.iter())
                .cloned()
                .collect();
            self.icons.retain_keys(&retained);
            let model = &self.model;
            self.tile_sources
                .retain(|win, _| model.minimized_tile_index(*win).is_some());
            self.tiles_unseen
                .retain(|win| model.minimized_tile_index(*win).is_some());
            self.sync_tile_reveal(receiving);
        }

        /// Keeps unseen the tiles of windows still going into the Dock, and fades in those that
        /// have landed with their pictures. Returns whether one starts to show.
        fn sync_tile_reveal(&mut self, receiving: bool) -> bool {
            let mut revealed = false;
            let unseen: Vec<WindowId> = self.tiles_unseen.iter().copied().collect();
            for window in unseen {
                let id = shell_core::minimized_utility_id(window);
                if receiving || self.icon_targets.picture_coming(window) {
                    self.ui.hold_utility_unseen(&id);
                } else {
                    self.tiles_unseen.remove(&window);
                    revealed |= self.ui.reveal_utility(&id);
                }
            }
            revealed
        }

        /// The icon of a minimized window's tile: its picture with its app's icon in the
        /// corner, drawn again only when either changes; its app's icon when there is none
        /// (no picture of it was ever taken). A tile that shows up while its window is still
        /// going into the Dock is kept unseen until it lands (`sync_tile_reveal`).
        fn ensure_tile_icon(
            &mut self,
            window: WindowId,
            app_id: &str,
            size: u32,
            receiving: bool,
        ) -> String {
            let key = shell_core::minimized_utility_id(window);
            let thumbnail = self.icon_targets.thumbnail(window);
            let badge = self.icons.get_cached_with_gen(&app_id.to_ascii_lowercase());
            if !self.tile_sources.contains_key(&window)
                && (receiving || self.icon_targets.picture_coming(window))
            {
                self.tiles_unseen.insert(window);
            }
            let source = TileSource {
                picture: thumbnail.as_ref().map_or(0, |t| t.generation),
                badge: badge.map_or(0, |(_, generation)| generation),
                size,
            };
            if self.tile_sources.get(&window) == Some(&source)
                && self.icons.get_cached(&key).is_some()
            {
                return key;
            }
            let tile = shell_render::compose_minimized_tile(
                thumbnail.as_ref().map(|t| &*t.picture),
                badge.map(|(icon, _)| icon),
                size,
            );
            self.icons.set_icon_exact(key.clone(), tile);
            self.tile_sources.insert(window, source);
            key
        }

        /// A window's picture arrived for its tile (or its app's icon changed): draws the tiles
        /// again; a window landed: fades its tile in. Returns whether any changed.
        fn refresh_tile_icons(&mut self) -> bool {
            let receiving = self.icon_targets.receiving(self.monitor.screen_rect);
            let stale = self.model.utilities().iter().any(|util| {
                let DockUtilityKind::Minimized { window, app_id } = &util.kind else {
                    return false;
                };
                let picture = self
                    .icon_targets
                    .thumbnail(*window)
                    .map_or(0, |t| t.generation);
                let badge = self
                    .icons
                    .get_cached_with_gen(&app_id.to_ascii_lowercase())
                    .map_or(0, |(_, generation)| generation);
                self.tile_sources
                    .get(window)
                    .is_none_or(|known| known.picture != picture || known.badge != badge)
            });
            if stale {
                self.ensure_all_icons(true);
            }
            self.sync_tile_reveal(receiving) || stale
        }

        /// Applies a live Recycle Bin fullness/count update and broadcasts it to secondary Docks.
        fn apply_trash_status(
            &mut self,
            is_full: bool,
            item_count: u64,
            window: &mut LayeredDockWindow,
        ) {
            if !self.model.set_trash_state(is_full, item_count) {
                return;
            }
            self.ui.set_utilities(self.model.utilities());
            self.ensure_all_icons(true);
            if let DockRole::Main(main) = &self.role {
                for other in &main.others {
                    other.tell(DockNote::TrashState {
                        is_full,
                        item_count,
                    });
                }
            }
            if !window.is_hidden() {
                self.render_and_present(window);
            }
        }

        /// The Recycle Bin, in the Finder that opens the user's folders.
        fn open_trash(&self) {
            if self.appearance.defaults.finder_for_mako_folders {
                self.open_finder_at(PathBuf::from(platform_windows::trash::NAME));
            } else {
                spawn_open_recycle_bin();
            }
        }

        fn empty_trash(&self, window: &LayeredDockWindow) {
            match &self.role {
                DockRole::Main(_) => spawn_empty_recycle_bin(window.hwnd()),
                DockRole::Other(link) => link.ask(DockRequest::EmptyTrash),
            }
        }

        fn trash_files(&self, paths: Vec<PathBuf>, window: &LayeredDockWindow) {
            if paths.is_empty() {
                return;
            }
            match &self.role {
                DockRole::Main(_) => spawn_move_paths_to_trash(paths, window.hwnd()),
                DockRole::Other(link) => link.ask(DockRequest::TrashFiles(paths)),
            }
        }

        fn utility_trash_index_at(&self, local_x: f32, local_y: f32) -> Option<usize> {
            let HitResult::Utility(u) = self.hit_at(local_x, local_y) else {
                return None;
            };
            matches!(
                self.model.utilities().get(u).map(|it| &it.kind),
                Some(DockUtilityKind::Trash { .. })
            )
            .then_some(u)
        }

        fn utility_stack_at(&self, local_x: f32, local_y: f32) -> Option<(usize, &PinnedStack)> {
            let HitResult::Utility(u) = self.hit_at(local_x, local_y) else {
                return None;
            };
            match self.model.utilities().get(u).map(|it| &it.kind) {
                Some(DockUtilityKind::Stack(stack)) => Some((u, stack)),
                _ => None,
            }
        }

        fn utility_drop_target_at(&self, local_x: f32, local_y: f32) -> Option<usize> {
            let HitResult::Utility(u) = self.hit_at(local_x, local_y) else {
                return None;
            };
            self.model.utilities().get(u).map(|_| u)
        }

        /// Changes the row (`change` says whether it did) and lays the Dock out for it, keeping
        /// the icons of apps that left so they shrink out.
        fn update_model(&mut self, change: impl FnOnce(&mut DockModel) -> bool) -> bool {
            let before: Vec<(String, usize)> = self
                .model
                .items()
                .iter()
                .enumerate()
                .map(|(i, item)| (item.app_id.clone(), i))
                .collect();
            let utilities_before: Vec<String> =
                self.model.utilities().iter().map(|u| u.id.clone()).collect();
            let changed = change(&mut self.model);
            if changed {
                // The same for a utility (a restored window's tile): it shrinks out with the
                // picture it had.
                let utilities_changed = utilities_before.len() != self.model.utilities().len()
                    || utilities_before
                        .iter()
                        .zip(self.model.utilities())
                        .any(|(id, u)| *id != u.id);
                if utilities_changed {
                    for (u, id) in utilities_before.into_iter().enumerate() {
                        if self.model.utilities().iter().any(|util| util.id == id) {
                            continue;
                        }
                        if let (Some(key), Some(&hash)) =
                            (self.utility_icon_keys.get(u), self.utility_icon_hashes.get(u))
                            && let Some((bitmap, generation)) = self.icons.get_cached_with_gen(key)
                        {
                            self.leaving_icons.insert(id, (hash, bitmap.clone(), generation));
                        }
                    }
                    self.ui.set_utilities(self.model.utilities());
                }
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
            changed
        }

        fn resolved_lang(&self) -> Language {
            self.menu_bar_cfg.language.resolve(self.system_lang)
        }

        fn resolved_24h(&self) -> bool {
            self.menu_bar_cfg.clock_24h.unwrap_or(self.system_24h)
        }

        fn apply_tray_snapshot(&mut self, live_items: &[TrayIconEntry]) {
            let next = select_pinned_tray_items(
                live_items,
                &self.pinned_tray_keys,
                MAX_PINNED_TRAY_BAR_ICONS,
            );
            if next != self.top_bar.pinned_tray {
                self.top_bar.pinned_tray = next;
                if !self.top_bar.is_empty() {
                    self.top_bar.relayout_all(
                        self.resolved_lang(),
                        self.battery,
                        &self.menu_bar_cfg,
                        self.replace_taskbar,
                    );
                    self.top_bar
                        .present_all(&self.theme, self.battery, &self.network);
                }
            }
        }

        /// Each top menu bar follows the app in front on its display, whose name and menus it shows.
        fn track_active_apps(&mut self) {
            if self.top_bar.track_active_apps(&self.windows, self.shell_pid) {
                self.top_bar.relayout_all(
                    self.resolved_lang(),
                    self.battery,
                    &self.menu_bar_cfg,
                    self.replace_taskbar,
                );
                self.top_bar
                    .present_all(&self.theme, self.battery, &self.network);
            }
        }

        fn update_top_bar_window_context(&mut self, window: &mut LayeredDockWindow) {
            if self.top_bar.is_empty() {
                return;
            }
            let bar_monitors: Vec<MonitorEntry> =
                self.top_bar.bars.iter().map(|b| b.monitor).collect();
            let strip = menu_bar_strip_dip(self.menu_bar_cfg.look.shape);
            let contexts =
                probe_monitors_window_context(&bar_monitors, strip, self.shell_pid);
            let mut needs_anim = false;
            for (bar, ctx) in self.top_bar.bars.iter_mut().zip(contexts) {
                bar.update_window_context(
                    ctx,
                    &self.menu_bar_cfg,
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
                self.wake_bar_animation(window);
            }
        }

        /// The wallpaper may have changed: each Dock's capture was told with its window, and here
        /// the ones the menu bars started for themselves are.
        fn refresh_wallpapers(&self) {
            if let DockRole::Main(main) = &self.role {
                main.window_animator.refresh_wallpapers();
            }
            for bar in &self.top_bar.bars {
                bar.refresh_own_wallpaper();
            }
        }

        fn top_bar_settle_geometry(
            &self,
        ) -> (Vec<(isize, ScreenRect, ScreenRect)>, Vec<ScreenRect>) {
            // Windows are not moved from under a bar that gets out of their way.
            let kept = self.menu_bar_cfg.hide_mode().keeps_its_place();
            let bars = self
                .top_bar
                .bars
                .iter()
                .filter(|_| kept)
                .map(|b| (b.monitor.hmon_raw, b.monitor.metrics.screen_rect, b.rect))
                .collect();
            let monitors = self
                .monitors
                .iter()
                .map(|m| m.metrics.screen_rect)
                .collect();
            (bars, monitors)
        }

        fn recheck_newly_shown_under_top_bar(&mut self, window: &mut LayeredDockWindow) {
            if !self.top_bar.is_empty() && self.window_settle.has_pending_newly_shown() {
                let (bars, monitors) = self.top_bar_settle_geometry();
                if self
                    .window_settle
                    .recheck_newly_shown(&bars, &monitors, self.shell_pid)
                {
                    self.wake_bar_animation(window);
                }
            }
        }

        fn rebuild_top_bars(&mut self, window: &mut LayeredDockWindow) {
            // The bars belong to the main Dock, on whichever display.
            if !self.is_main() {
                return;
            }
            self.monitors = all_monitors_metrics();
            self.window_settle.cancel_all();
            // Release the old bars' `ABE_TOP` appbars first. Each bar reserves its strip as a real
            // appbar, as the Dock does: Mako never writes the work area itself, and with the
            // taskbar replaced it is set to automatically hide, so it reserves nothing.
            self.top_bar.destroy_all();
            self.top_bar.rebuild_monitors(
                &self.monitors,
                &self.menu_bar_cfg,
                window.hwnd(),
                window.dcomp_ctx(),
                true,
            );
            self.sync_glass_captures(window, false);
            self.monitor = primary_monitor_metrics();
            window.set_menubar_status_timer(self.menu_bar_cfg.enabled);
            if self.menu_bar_cfg.enabled {
                let (_, next_ms) = self.top_bar.update_clock(
                    self.resolved_lang(),
                    self.resolved_24h(),
                    &self.menu_bar_cfg,
                );
                window.schedule_clock_timer(next_ms);
                self.top_bar
                    .track_active_apps(&self.windows, self.shell_pid);
                self.top_bar.relayout_all(
                    self.resolved_lang(),
                    self.battery,
                    &self.menu_bar_cfg,
                    self.replace_taskbar,
                );
                self.update_top_bar_window_context(window);
                self.top_bar
                    .present_all(&self.theme, self.battery, &self.network);
                if !self.top_bar.is_empty() {
                    let (bars, monitors) = self.top_bar_settle_geometry();
                    if self.window_settle.settle_open_windows(
                        &self.windows,
                        &bars,
                        &monitors,
                        self.shell_pid,
                    ) {
                        self.wake_bar_animation(window);
                    }
                }
                if self.menu_bar_cfg.show_tray.is_visible(self.replace_taskbar)
                    && !self.pinned_tray_keys.is_empty()
                    && let Some(refresher) = &mut self.tray_refresher
                {
                    refresher.request_refresh(&self.pinned_tray_keys, true);
                }
            }
            if self.menu_bar_cfg.search_hotkey_enabled && self.spotlight_hotkey.is_none() {
                self.spotlight_hotkey = SpotlightHotkeyGuard::register_hotkey(
                    window.hwnd(),
                    self.menu_bar_cfg.spotlight_hotkey,
                )
                .ok();
            } else if !self.menu_bar_cfg.search_hotkey_enabled {
                self.spotlight_hotkey = None;
            }
        }

        /// Settings → Menu Bar changed. Every Dock follows its language (their menus use it);
        /// the main Dock, which owns the bars, rebuilds or relays them out live.
        fn apply_menu_bar(&mut self, next: MenuBarConfig, window: &mut LayeredDockWindow) {
            let previous = std::mem::replace(&mut self.menu_bar_cfg, next);
            self.model
                .set_trash_label(ui_strings(self.resolved_lang()).dock_trash);
            self.ui.set_utilities(self.model.utilities());
            if previous == next || !self.is_main() {
                return;
            }
            if previous.spotlight_clipboard_history != next.spotlight_clipboard_history
                && let DockRole::Main(main) = &self.role
                && let Some(clipboard) = &main.clipboard
            {
                let island = self.appearance.island.has(IslandModule::Clipboard);
                clipboard.set_enabled(next.spotlight_clipboard_history || island);
            }
            let want_media_watch = next.enabled && next.show_now_playing;
            let had_media_watch = previous.enabled && previous.show_now_playing;
            if want_media_watch != had_media_watch {
                if let DockRole::Main(main) = &mut self.role {
                    main.media_watch = want_media_watch.then(|| {
                        let watch = MediaWatcher::start(MediaPlaybackState::default());
                        let wake = main.wake;
                        watch.on_change(move || wake.wake());
                        watch
                    });
                }
                if !want_media_watch {
                    self.now_playing_media = MediaPlaybackState::default();
                    self.top_bar.set_now_playing(None);
                }
            }
            if (previous.search_hotkey_enabled, previous.spotlight_hotkey)
                != (next.search_hotkey_enabled, next.spotlight_hotkey)
            {
                // Drop old guard first so Win32 releases the hotkey ID before re-registering.
                self.spotlight_hotkey = None;
                self.spotlight_hotkey = if next.search_hotkey_enabled {
                    SpotlightHotkeyGuard::register_hotkey(window.hwnd(), next.spotlight_hotkey).ok()
                } else {
                    None
                };
            }
            let reshaped = previous.look.shape != next.look.shape;
            let (hid, hides) = (previous.hide_mode(), next.hide_mode());
            if (previous.enabled, previous.multi_monitor) != (next.enabled, next.multi_monitor)
                || (reshaped && !self.top_bar.reshape(next.look.shape))
            {
                // Bars come and go with their appbar strips, so the Dock re-measures too.
                self.rebuild_top_bars(window);
                self.sync_glass_captures(window, true);
                self.refresh_geometry_and_buffers();
                self.render_and_present(window);
                return;
            }
            if !next.enabled || self.top_bar.is_empty() {
                return;
            }
            let (_, next_ms) = self.top_bar.update_clock(
                self.resolved_lang(),
                self.resolved_24h(),
                &self.menu_bar_cfg,
            );
            window.schedule_clock_timer(next_ms);
            self.top_bar.relayout_all(
                self.resolved_lang(),
                self.battery,
                &self.menu_bar_cfg,
                self.replace_taskbar,
            );
            if previous.show_tray != next.show_tray
                && next.show_tray.is_visible(self.replace_taskbar)
                && !self.pinned_tray_keys.is_empty()
                && let Some(refresher) = &mut self.tray_refresher
            {
                refresher.request_refresh(&self.pinned_tray_keys, true);
            }
            if hid != hides {
                self.top_bar.keep_place(hides.keeps_its_place());
                self.update_top_bar_window_context(window);
            }
            self.top_bar
                .present_all(&self.theme, self.battery, &self.network);
            if reshaped || hid.keeps_its_place() != hides.keeps_its_place() {
                // Its strip is another, and what is kept out of it with it.
                self.update_top_bar_window_context(window);
                let (bars, monitors) = self.top_bar_settle_geometry();
                let pid = self.shell_pid;
                if self.window_settle.settle_open_windows(&self.windows, &bars, &monitors, pid) {
                    self.wake_bar_animation(window);
                }
                self.refresh_geometry_and_buffers();
                self.render_and_present(window);
            }
            if previous.look != next.look && self.top_bar.any_animating() {
                self.wake_bar_animation(window);
            }
        }

        fn open_folder_preferred(&self, path: PathBuf) {
            if self.appearance.defaults.finder_for_mako_folders {
                self.open_finder_at(path);
            } else {
                open_folder_in_explorer(&path);
            }
        }

        fn open_finder_at(&self, path: PathBuf) {
            self.show_in_finder(DockMessage::OpenAt { path: path.clone() }, &path);
        }

        fn user_home() -> PathBuf {
            std::env::var_os("USERPROFILE").map_or_else(|| PathBuf::from(r"C:\"), PathBuf::from)
        }

        /// Has an open Finder show something, or starts one at `folder`: from another thread, as
        /// the Finder is waited for.
        fn show_in_finder(&self, message: DockMessage, folder: &Path) {
            let ipc_mode = if self.theme.mode.is_dark() {
                IpcThemeMode::Dark
            } else {
                IpcThemeMode::Light
            };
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
                folder.to_string_lossy().into_owned(),
            ];
            spawn_open_or_launch_finder(
                message,
                ipc_mode,
                resolved,
                args,
                DockLaunchTrace::begin(),
                None,
                FocusReturn::default(),
            );
        }

        fn apply_top_bar_effect(&mut self, effect: TopBarEffect, window: &mut LayeredDockWindow) {
            match effect {
                TopBarEffect::None | TopBarEffect::ActivatedExternal => {}
                TopBarEffect::SetTheme(next_mode) => {
                    let mut appearance = self.appearance;
                    appearance.glass.style = GlassMode::fixed(next_mode);
                    self.apply_appearance(appearance, window);
                    spawn_notify_settings(appearance);
                }
                TopBarEffect::SetInterfaceTheme(interface) => {
                    let mut appearance = self.appearance;
                    appearance.interface = interface;
                    appearance.glass.style = match interface {
                        InterfaceTheme::Light => GlassMode::LightGlass,
                        InterfaceTheme::Dark => GlassMode::DarkGlass,
                        InterfaceTheme::Auto => GlassMode::MatchSystem,
                    };
                    self.apply_appearance(appearance, window);
                    spawn_notify_settings(appearance);
                }
                // Mako's own Preferences are Settings (Menu Bar and the rest).
                TopBarEffect::OpenSettings => spawn_open_settings(),
                TopBarEffect::OpenSettingsPage(page) => spawn_open_settings_page(page),
                TopBarEffect::OpenFinderAt(path) => {
                    self.open_folder_preferred(path);
                }
                TopBarEffect::ShowInFinder(message) => {
                    if self.appearance.defaults.finder_for_mako_folders {
                        self.show_in_finder(*message, &Self::user_home());
                    } else {
                        spawn_show_in_finder_or_explorer(*message, Self::user_home());
                    }
                }
                TopBarEffect::LaunchTarget(target) => {
                    let program = target.rsplit(['\\', '/']).next().unwrap_or(&target);
                    if program.eq_ignore_ascii_case("mako-finder.exe") {
                        self.open_finder_at(Self::user_home());
                    } else if let Some(win) = self.window_of_target(&target) {
                        self.bring_forward(win);
                    } else {
                        open_shell_target(&target);
                    }
                }
                TopBarEffect::FocusWindow(win) => self.bring_forward(win),
                TopBarEffect::EmptyTrash => {
                    self.empty_trash(window);
                }
                TopBarEffect::ClearClipboardHistory => {
                    if let DockRole::Main(main) = &self.role
                        && let Some(clipboard) = &main.clipboard
                    {
                        clipboard.clear();
                    }
                }
                TopBarEffect::WelcomeCompleted { open_settings } => {
                    if let DockRole::Main(main) = &mut self.role
                        && !main.onboarding_completed
                    {
                        main.onboarding_completed = true;
                        let _ = self.write_config();
                    }
                    if open_settings {
                        spawn_open_settings();
                    }
                }
                TopBarEffect::MissionControl => self.mission_control(MissionRequest::Toggle),
                TopBarEffect::Emojis => {
                    self.pending_modal = Some(DeferredTopBarModal::Emojis);
                    window.queue_top_bar_modal();
                }
                // Turned off there is nothing in it: where it is turned on, then.
                TopBarEffect::Clipboard if !self.appearance.clipboard.win_v => {
                    spawn_open_settings_page(shell_core::SettingsPage::Defaults);
                }
                TopBarEffect::Clipboard => {
                    self.pending_modal = Some(DeferredTopBarModal::Clipboard);
                    window.queue_top_bar_modal();
                }
                TopBarEffect::ToolsAllowed(yes) => self.tools_allowed(yes),
                TopBarEffect::QuitMako => {
                    self.shutdown_before_exit(window);
                }
            }
        }

        /// The window to bring forward for `target`, picked in the launcher or Spotlight, when the
        /// app it starts is running.
        fn window_of_target(&self, target: &str) -> Option<WindowId> {
            let app = started_app(target)?;
            let its: Vec<WindowId> = self
                .windows
                .iter()
                // The browser that runs the sites' apps is not one of them.
                .filter(|window| app.is(&window.exe_path) && !shell_core::is_site_app(&window.app_id))
                .map(|window| window.id)
                .collect();
            let mut items = self.model.items().iter();
            items
                .find(|item| item.windows.iter().any(|win| its.contains(win)))
                .and_then(|item| item.primary_window())
        }

        /// Brings `win` forward with the motion it has from the Dock: out of its icon when it is
        /// minimized, or over what covers it.
        fn bring_forward(&mut self, win: WindowId) {
            let icon = self
                .model
                .items()
                .iter()
                .position(|item| item.windows.contains(&win))
                .map_or_else(|| self.glass_screen_rect(), |idx| self.icon_screen_rect(idx));
            let trace = DockLaunchTrace::begin();
            let animated = if self.tracker.is_window_minimized(win) {
                self.try_restore(win, icon, trace)
            } else {
                self.try_activate(win, trace)
            };
            if !animated {
                self.tracker.activate_from_switcher(win, trace);
            }
        }

        /// A window minimized or closed with the lights Mako put on it goes as one minimized or
        /// closed in the Dock.
        fn handle_strip_action(&mut self, action: TitleStripAction) {
            match action {
                TitleStripAction::Close(win) => self.close_window(win),
                TitleStripAction::Zoom(win) => {
                    let zoom = Box::new(move || platform_windows::zoom_now(win));
                    match &self.role {
                        DockRole::Main(main) => main.window_animator.start_zoom(win, zoom),
                        DockRole::Other(_) => zoom(),
                    }
                }
                TitleStripAction::Press(win) => {
                    if let DockRole::Main(main) = &self.role {
                        main.window_animator.window_pressed(win);
                    }
                }
                TitleStripAction::Minimize(win) => {
                    let app = self.windows.iter().find(|window| window.id == win);
                    let app = app.map(|app| app.app_id.clone());
                    self.minimize_into_its_dock(win, app.as_deref());
                }
            }
        }

        /// Mission Control, App Exposé or the Desktop corner: the main Dock runs them, the others
        /// ask it to.
        fn mission_control(&mut self, request: MissionRequest) {
            match &self.role {
                DockRole::Main(main) => {
                    if let Some(mission) = &main.mission_control {
                        mission.request(request);
                    }
                }
                DockRole::Other(link) => link.ask(DockRequest::Mission(request)),
            }
        }

        fn handle_mission_action(&mut self, action: MissionAction, window: &mut LayeredDockWindow) {
            match action {
                // A minimized one comes out of the Dock, once Mission Control is gone. One in the
                // grid is brought forward as it is: Mission Control's own motion takes it back to
                // its place, and the Dock's (which draws the window in its stead) would blink in
                // its picture.
                MissionAction::Activate(win) => {
                    if self.tracker.is_window_minimized(win) {
                        self.bring_forward(win);
                    } else {
                        self.tracker.activate_from_switcher(win, DockLaunchTrace::begin());
                    }
                }
                MissionAction::Launcher(display) => {
                    if !launcher_open() {
                        self.open_launcher(Some(display), window);
                    }
                }
            }
        }

        fn handle_switcher_action(&mut self, action: SwitcherAction) {
            let icon_rect_for = |app: &Self, win: WindowId, app_id: &str| {
                let icon = app.icon_targets.rect_for_window(win, Some(app_id));
                icon.unwrap_or_else(|| app.glass_screen_rect())
            };
            match action {
                SwitcherAction::Activate { app_id, window_id } => {
                    let icon_rect = icon_rect_for(self, window_id, &app_id);
                    let trace = DockLaunchTrace::begin();
                    if self.tracker.is_window_minimized(window_id) {
                        if !self.try_restore(window_id, icon_rect, trace) {
                            self.tracker.activate_from_switcher(window_id, trace);
                        }
                    } else if !self.try_activate(window_id, trace) {
                        self.tracker.activate_from_switcher(window_id, trace);
                    }
                }
                SwitcherAction::HideWindows { app_id, windows } => {
                    for win_id in windows {
                        if !self.tracker.is_window_minimized(win_id) {
                            self.minimize_into_its_dock(win_id, Some(&app_id));
                        }
                    }
                }
                SwitcherAction::CloseWindows { windows } => {
                    for win_id in windows {
                        self.close_window(win_id);
                    }
                }
            }
        }

        fn shutdown_before_exit(&mut self, window: &mut LayeredDockWindow) {
            // Off the screen at once: nothing below may leave a Dock frozen there.
            window.set_hidden(true);
            if self.settings_save_after.is_some() {
                self.save_config();
            }
            self.names = None;
            // The top bars give their strips back first, like the Docks below.
            self.window_settle.cancel_all();
            self.top_bar.destroy_all();
            self.tray_refresher = None;
            self.spotlight_hotkey = None;
            let main = match &mut self.role {
                DockRole::Main(main) => main,
                DockRole::Other(link) => {
                    // The whole shell exits, from the main Dock.
                    link.ask(DockRequest::Exit);
                    return;
                }
            };
            // Whatever it ends up waiting on, the shell is gone in a few seconds.
            end_process_after(EXIT_DEADLINE);
            // Explorer has its desktop back.
            main.desktop = None;
            // The other Docks leave the screen while this one stops its services.
            for other in &main.others {
                other.tell(DockNote::Quit);
            }
            // The Windows key and intercepted system shortcuts return to Windows at once.
            main.system_shortcuts = None;
            // So do the dialogs to open and save.
            platform_windows::file_dialogs::end();
            // Every window has its own buttons back.
            main.title_strips = None;
            main.window_animator.shutdown();
            main.switcher = None;
            main.mission_control = None;
            main.hud = None;
            main.island = None;
            main.clipboard = None;
            main.media_watch = None;
            main.trash_monitor = None;
            main.win_hooks = None;
            main.window_sync = None;
            main.keep_tools_out();
            // The other Docks give their strips back before the taskbar comes back. Explorer
            // tells this Dock about each strip that goes and waits for its answer, so this
            // waits answering it (a plain sleep left both waiting, the Docks frozen on screen).
            let others = &main.others;
            wait_answering_messages(Instant::now() + OTHER_DOCKS_STOP_WAIT, || {
                !others.iter().any(OtherDock::running)
            });
            main.others.clear();
            // Put back before the recovery watchdog is told the shell put everything back.
            main.window_shadows = None;
            main.taskbar.restore();
            shutdown_recovery_watchdog();
            window.request_quit();
        }

        /// Where an icon is with the Dock in place, also while it is slid away or on its way.
        fn icon_screen_rect(&self, idx: usize) -> ScreenRect {
            let origin_x = self.window_rect.x as f32 - self.slide_offset.0;
            let origin_y = self.window_rect.y as f32 - self.slide_offset.1;
            // By item, not by position: while an icon shrinks out of the row the scene holds an
            // extra slot for it, so scene positions and model indices disagree.
            if let Some(slot) = self
                .scene
                .icons
                .iter()
                .find(|slot| slot.item_index == idx && slot.leaving.is_none())
            {
                ScreenRect::new(
                    (origin_x + slot.rect.x).round() as i32,
                    (origin_y + slot.rect.y).round() as i32,
                    slot.rect.width.round().max(1.0) as i32,
                    slot.rect.height.round().max(1.0) as i32,
                )
            } else {
                let pill = self.scene.pill_rect;
                let size = self.theme.base_icon_size.round().max(32.0) as i32;
                ScreenRect::new(
                    (origin_x + pill.center_x()).round() as i32 - size / 2,
                    (origin_y + pill.center_y()).round() as i32 - size / 2,
                    size,
                    size,
                )
            }
        }

        /// The Dock's glass on screen, as drawn now (magnified included).
        fn glass_screen_rect(&self) -> ScreenRect {
            let pill = self.scene.pill_rect;
            ScreenRect::new(
                self.window_rect.x + pill.x.floor() as i32,
                self.window_rect.y + pill.y.floor() as i32,
                pill.width.ceil() as i32,
                pill.height.ceil() as i32,
            )
        }

        /// Where the Dock draws on screen: its glass and every icon, a magnified or a bouncing
        /// one above the glass included. Window animations leave it out of their screen copies,
        /// or the copy shows the Dock as it was around the real one.
        fn drawn_screen_rect(&self) -> ScreenRect {
            let drawn = self.scene.drawn_bounds();
            let (x0, y0) = (drawn.x.floor() as i32, drawn.y.floor() as i32);
            let (x1, y1) = (drawn.right().ceil() as i32, drawn.bottom().ceil() as i32);
            ScreenRect::new(
                self.window_rect.x + x0,
                self.window_rect.y + y0,
                x1 - x0,
                y1 - y0,
            )
        }

        /// Tells the window animations where this Dock is: they go behind it, and keep their
        /// screen copies out of wherever it draws.
        fn place_dock(&self, window: &LayeredDockWindow) {
            self.icon_targets.place_dock(DockPlace {
                hwnd: window.dock_hwnd_raw(),
                display: self.monitor.screen_rect,
                glass: self.drawn_screen_rect(),
                capture: window.capture_source(),
            });
        }

        fn sync_icon_targets(&mut self, window: &LayeredDockWindow) {
            self.place_dock(window);
            let mut by_window = HashMap::with_capacity(self.model.items().len() * 2);
            let mut by_app = HashMap::with_capacity(self.model.items().len());
            for (idx, item) in self.model.items().iter().enumerate() {
                let rect = self.icon_screen_rect(idx);
                by_app.insert(item.app_id.to_ascii_lowercase(), rect);
                for &win_id in &item.windows {
                    by_window.insert(win_id, rect);
                }
            }
            // A window in a tile comes out of it, and goes back into it.
            for win_id in self.model.minimized_windows() {
                if let Some(rect) = self.tile_screen_rect(win_id) {
                    by_window.insert(win_id, rect);
                }
            }
            let next_tile = if self.model.minimize_into_app_icon() {
                None
            } else {
                // No window's in particular: they all go to the same place.
                let any = WindowId(0);
                self.ui
                    .tile_landing(&self.model, any, &self.theme, self.canvas_size())
                    .map(|tile| self.resting_screen_rect(tile))
            };
            let display = (!self.is_main()).then_some(self.monitor.screen_rect);
            let pill = self.scene.pill_rect;
            let size = self.theme.base_icon_size.round().max(32.0) as i32;
            let pill_center = ScreenRect::new(
                (self.window_rect.x as f32 - self.slide_offset.0 + pill.center_x()).round() as i32
                    - size / 2,
                (self.window_rect.y as f32 - self.slide_offset.1 + pill.center_y()).round() as i32
                    - size / 2,
                size,
                size,
            );
            if self.is_main() {
                self.icon_targets.update(by_window, by_app, pill_center);
            } else {
                self.icon_targets.update_other(
                    self.monitor.screen_rect,
                    by_window,
                    by_app,
                    pill_center,
                );
            }
            self.icon_targets.set_next_tile(display, next_tile);
        }

        /// The Dock's screen rect of `slot`, wherever it is drawn now.
        fn slot_screen_rect(&self, slot: &IconSlotLayout) -> ScreenRect {
            let origin_x = self.window_rect.x as f32 - self.slide_offset.0;
            let origin_y = self.window_rect.y as f32 - self.slide_offset.1;
            ScreenRect::new(
                (origin_x + slot.rect.x).round() as i32,
                (origin_y + slot.rect.y).round() as i32,
                slot.rect.width.round().max(1.0) as i32,
                slot.rect.height.round().max(1.0) as i32,
            )
        }

        /// Where minimized `win`'s tile is on screen, when it has one in this Dock.
        fn tile_screen_rect(&self, win: WindowId) -> Option<ScreenRect> {
            let u = self.model.minimized_tile_index(win)?;
            let slot = self
                .scene
                .icons
                .iter()
                .find(|slot| slot.utility_index == Some(u) && !slot.is_dragged)?;
            Some(self.slot_screen_rect(slot))
        }

        /// Where `win` lands when it is minimized (`DockUiState::landing`), with the Dock in place.
        fn landing_rect(&self, win: WindowId) -> Option<ScreenRect> {
            let rect = self.ui.landing(&self.model, win, &self.theme, self.canvas_size())?;
            Some(self.resting_screen_rect(rect))
        }

        fn canvas_size(&self) -> (u32, u32) {
            (self.window_rect.width as u32, self.window_rect.height as u32)
        }

        /// `rect` of a row laid out anew, which no slide has moved.
        fn resting_screen_rect(&self, rect: RectF) -> ScreenRect {
            ScreenRect::new(
                (self.window_rect.x as f32 + rect.x).round() as i32,
                (self.window_rect.y as f32 + rect.y).round() as i32,
                rect.width.round().max(1.0) as i32,
                rect.height.round().max(1.0) as i32,
            )
        }

        /// Tells the windows on their way into this Dock where they land as it is now: the
        /// pointer may come or go meanwhile, and an app open or close.
        fn publish_landings(&self) {
            for win in self.icon_targets.going_into(self.monitor.screen_rect) {
                if let Some(landing) = self.landing_rect(win) {
                    self.icon_targets.set_landing(win, landing);
                }
            }
        }

        /// Where the top of the glass sits at rest, in canvas pixels (`0` before it was ever at
        /// rest): a Dock sliding back in rises to it.
        fn rest_pill_top(&self) -> f32 {
            if self.rest_glass.is_empty() {
                return 0.0;
            }
            ((self.rest_glass.y - self.window_rect.y) as f32)
                .clamp(0.0, self.window_rect.height as f32)
        }

        /// Makes a hidden Dock that starts sliding back in clickable at once, not when its slide
        /// settles: the input window covers the Dock's column from where it rests down to the
        /// bottom of its canvas, so wherever the sliding Dock is drawn the pointer reaches it,
        /// and `hit_test_interactive` follows what is drawn. The tight region comes back when
        /// the slide ends.
        fn install_reveal_hit_region(&mut self, window: &mut LayeredDockWindow) {
            let pill = self.scene.pill_rect;
            let cw = self.window_rect.width as f32;
            let ch = self.window_rect.height as f32;
            match self.dock_position() {
                DockPosition::Bottom => {
                    let top = self.rest_pill_top();
                    window.set_interactive_shapes(
                        [pill.x, top, pill.width, pill.height],
                        self.scene.pill_corner_radius,
                        &[[pill.x, top, pill.width, (ch - top).max(1.0)]],
                    );
                }
                DockPosition::Left => {
                    let right = if self.rest_glass.is_empty() {
                        cw
                    } else {
                        ((self.rest_glass.right() - self.window_rect.x) as f32).clamp(1.0, cw)
                    };
                    window.set_interactive_shapes(
                        [0.0, pill.y, right, pill.height],
                        self.scene.pill_corner_radius,
                        &[[0.0, pill.y, right, pill.height]],
                    );
                }
                DockPosition::Right => {
                    let left = if self.rest_glass.is_empty() {
                        0.0
                    } else {
                        ((self.rest_glass.x - self.window_rect.x) as f32).clamp(0.0, cw)
                    };
                    window.set_interactive_shapes(
                        [left, pill.y, (cw - left).max(1.0), pill.height],
                        self.scene.pill_corner_radius,
                        &[[left, pill.y, (cw - left).max(1.0), pill.height]],
                    );
                }
            }
            // A hover while it slides puts up the hover envelope (with room to magnify).
            self.hit_region_mode = HitRegionMode::Unset;
        }

        fn install_gpu_hit_region(&mut self, window: &mut LayeredDockWindow, force_tight: bool) {
            let pill = self.scene.pill_rect;
            let pill_arr = [pill.x, pill.y, pill.width, pill.height];
            let pos = self.dock_position();
            let cw = self.window_rect.width as f32;
            let ch = self.window_rect.height as f32;
            if !force_tight && self.is_animating {
                if self.hit_region_mode == HitRegionMode::HoverEnvelope {
                    return;
                }
                if self.is_hovering {
                    let extra =
                        (self.theme.base_icon_size * (self.theme.max_magnification - 1.0) + 18.0)
                            .ceil();
                    let env = match pos {
                        DockPosition::Bottom => {
                            let edge = ch.max(pill.bottom());
                            let env_x = (pill.x - 48.0).max(4.0);
                            let env_r = (pill.right() + 48.0).min((cw - 4.0).max(env_x + 16.0));
                            let top = if self.slide.value() > 0.0 {
                                pill.y.min(self.rest_pill_top())
                            } else {
                                pill.y
                            };
                            let env_y = (top - extra).max(0.0);
                            [env_x, env_y, env_r - env_x, (edge - env_y).max(16.0)]
                        }
                        DockPosition::Left => {
                            let env_y = (pill.y - 48.0).max(4.0);
                            let env_b = (pill.bottom() + 48.0).min((ch - 4.0).max(env_y + 16.0));
                            let env_r = (pill.right() + extra).min(cw).max(16.0);
                            [0.0, env_y, env_r, env_b - env_y]
                        }
                        DockPosition::Right => {
                            let edge = cw.max(pill.right());
                            let env_y = (pill.y - 48.0).max(4.0);
                            let env_b = (pill.bottom() + 48.0).min((ch - 4.0).max(env_y + 16.0));
                            let env_x = (pill.x - extra).max(0.0);
                            [env_x, env_y, (edge - env_x).max(16.0), env_b - env_y]
                        }
                    };
                    window.set_interactive_shapes(pill_arr, self.scene.pill_corner_radius, &[env]);
                    self.hit_region_mode = HitRegionMode::HoverEnvelope;
                }
                return;
            }
            // Each icon and the glass reach flush to the Dock's screen edge.
            let extra_rects: Vec<[f32; 4]> = match pos {
                DockPosition::Bottom => {
                    let edge = ch.max(pill.bottom());
                    self.scene
                        .icons
                        .iter()
                        .map(|slot| {
                            let r = slot.rect;
                            [r.x, r.y, r.width, (edge - r.y).max(r.height)]
                        })
                        .chain(std::iter::once([
                            pill.x,
                            pill.y,
                            pill.width,
                            (edge - pill.y).max(pill.height),
                        ]))
                        .collect()
                }
                DockPosition::Left => self
                    .scene
                    .icons
                    .iter()
                    .map(|slot| {
                        let r = slot.rect;
                        [0.0, r.y, r.right().max(r.width), r.height]
                    })
                    .chain(std::iter::once([0.0, pill.y, pill.right(), pill.height]))
                    .collect(),
                DockPosition::Right => {
                    let edge = cw.max(pill.right());
                    self.scene
                        .icons
                        .iter()
                        .map(|slot| {
                            let r = slot.rect;
                            [r.x, r.y, (edge - r.x).max(r.width), r.height]
                        })
                        .chain(std::iter::once([
                            pill.x,
                            pill.y,
                            (edge - pill.x).max(pill.width),
                            pill.height,
                        ]))
                        .collect()
                }
            };
            window.set_interactive_shapes(pill_arr, self.scene.pill_corner_radius, &extra_rects);
            self.hit_region_mode = HitRegionMode::Tight;
        }

        /// Tells the launcher, which comes out of this glass, where it is drawn now.
        fn publish_glass(&self, window: &LayeredDockWindow) {
            let pill = self.scene.pill_rect;
            let now = [
                self.window_rect.x as f32 + pill.x,
                self.window_rect.y as f32 + pill.y,
                pill.width,
                pill.height,
            ];
            let rest = if self.is_hovering && self.slide_px == 0.0 {
                let r = self.rest_glass;
                [r.x as f32, r.y as f32, r.width as f32, r.height as f32]
            } else {
                let (dx, dy) = self.slide_offset;
                [now[0] - dx, now[1] - dy, now[2], now[3]]
            };
            publish_dock_glass(
                window.ipc_wake_handle(),
                self.monitor.screen_rect,
                DockGlass {
                    now,
                    rest,
                    corner_radius: self.scene.pill_corner_radius,
                    side: match self.dock_position() {
                        DockPosition::Bottom => DockSide::Bottom,
                        DockPosition::Left => DockSide::Left,
                        DockPosition::Right => DockSide::Right,
                    },
                },
            );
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
            let slide = self.slide.value();
            self.slide_px = 0.0;
            self.slide_offset = (0.0, 0.0);
            if slide == 0.0 && !self.is_hovering {
                self.rest_glass = self.glass_screen_rect();
            } else if slide > 0.0 {
                self.slide_px = self.scene.slide_travel() * slide;
                self.slide_offset = self.scene.shift_off_edge(self.slide_px);
            }

            self.publish_glass(window);

            if self.icon_keys.len() != self.model.items().len()
                || self.utility_icon_keys.len() != self.model.utilities().len()
            {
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
                        let (key, bitmap, generation) = if let Some(u) = slot.utility_index {
                            let key = self
                                .utility_icon_hashes
                                .get(u)
                                .copied()
                                .unwrap_or(0x8000_0000_0000_0000 | u as u64);
                            let (bitmap, generation) = self
                                .utility_icon_keys
                                .get(u)
                                .and_then(|k| self.icons.get_cached_with_gen(k))
                                .map_or((None, 0), |(bmp, g)| (Some(bmp), g));
                            (key, bitmap, generation)
                        } else if let Some(app_id) = slot.leaving.as_deref() {
                            self.leaving_icons
                                .get(app_id)
                                .map_or((u64::MAX, None, 0), |(hash, bmp, g)| {
                                    (*hash, Some(bmp), *g)
                                })
                        } else {
                            let i = slot.item_index;
                            let key = self.icon_key_hashes.get(i).copied().unwrap_or(i as u64);
                            let (bitmap, generation) = self
                                .icon_keys
                                .get(i)
                                .and_then(|k| self.icons.get_cached_with_gen(k))
                                .map_or((None, 0), |(bmp, g)| (Some(bmp), g));
                            (key, bitmap, generation)
                        };
                        let dot = (!slot.is_dragged
                            && slot.utility_index.is_none()
                            && slot.is_running
                            && self.theme.show_indicators)
                            .then_some((
                                [slot.dot_center.0, slot.dot_center.1],
                                self.theme.dot_radius,
                                self.theme.dot_light,
                            ));
                        let badge = slot
                            .attention_badge()
                            .map(|(center, radius)| (center, radius, 0xFF_FF3B30));
                        GpuDockIcon {
                            key,
                            generation,
                            bitmap,
                            rect: [slot.rect.x, slot.rect.y, slot.rect.width, slot.rect.height],
                            dot,
                            badge,
                            opacity: slot.opacity,
                            is_dragged: slot.is_dragged,
                        }
                    })
                    .collect();
                let separators: Vec<([f32; 4], f32)> = self
                    .scene
                    .separators
                    .iter()
                    .map(|sep| ([sep.x, sep.y, sep.width, sep.height], self.theme.separator_light))
                    .collect();
                let overlay = GpuDockOverlay {
                    icons: &gpu_icons,
                    separators: &separators,
                };
                if let Err(err) = window.present_gpu_scene(
                    self.window_rect,
                    [pill.x, pill.y, pill.width, pill.height],
                    self.slide_offset,
                    self.dock_position(),
                    self.scene.pill_corner_radius,
                    &self.theme,
                    &overlay,
                ) {
                    diag_log(&format!("present failed: {err}"));
                }
                self.install_gpu_hit_region(window, false);
                // Every frame, hover and animation included.
                self.place_dock(window);
                self.publish_landings();
                if !self.is_hovering && !self.is_animating {
                    self.sync_icon_targets(window);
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
                self.scene.icons.iter().map(|slot| {
                    if let Some(u) = slot.utility_index {
                        self.utility_icon_keys
                            .get(u)
                            .and_then(|key| self.icons.get_cached(key))
                    } else if let Some(app_id) = slot.leaving.as_deref() {
                        self.leaving_icons.get(app_id).map(|(_, bmp, _)| bmp)
                    } else {
                        self.icon_keys
                            .get(slot.item_index)
                            .and_then(|key| self.icons.get_cached(key))
                    }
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
            self.publish_landings();
            // Genie targets are the icons at rest, with the Dock slid away too.
            if !self.is_hovering && !self.is_animating {
                self.sync_icon_targets(window);
            }
        }

        /// Wakes the animation loop for the Dock: the next tick renders it.
        fn wake_animation(&mut self, window: &mut LayeredDockWindow) {
            self.dock_frame_owed = true;
            self.wake_bar_animation(window);
        }

        /// Wakes the animation loop for the menu bar or a window settle only: a still Dock is
        /// not rendered again on its ticks.
        fn wake_bar_animation(&mut self, window: &mut LayeredDockWindow) {
            if !self.is_animating {
                let now = Instant::now();
                self.last_tick = now;
                self.is_animating = true;
                self.anim_telemetry.start(now);
                let _ = window.take_unshown_frames();
                window.set_animating(true);
            }
        }

        fn sync_island(&mut self, window: &LayeredDockWindow) {
            let look = AlertLook {
                appearance: self.appearance,
                theme: self.theme.clone(),
            };
            if let DockRole::Main(main) = &mut self.role {
                main.sync_island(look, window.capture_source());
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
            // `set_appearance` writes the menu bar, HUD, and Window Switcher flags too.
            cfg.set_appearance(self.appearance, mode);
            cfg.pinned_tray_items = self.pinned_tray_keys.clone();
            if let DockRole::Main(main) = &self.role {
                cfg.run_as_admin = main.run_as_admin;
                cfg.tool_control = main.tool_control;
                cfg.dynamic_wallpaper = main.dynamic_wallpaper;
                cfg.light_wallpaper = main.light_wallpaper.clone();
                cfg.dark_wallpaper = main.dark_wallpaper.clone();
                cfg.onboarding_completed = main.onboarding_completed;
            }
            if let Err(err) = cfg.save(&self.config_path) {
                diag_log(&format!("saving dock config failed: {err}"));
                return false;
            }
            true
        }

        fn save_config(&self) {
            self.write_config();
        }

        fn open_finder_from_shortcut(&self, window: &LayeredDockWindow) {
            let initial_dir = std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\"));
            let is_dark = self.theme.mode.is_dark();
            let ipc_mode = if is_dark {
                IpcThemeMode::Dark
            } else {
                IpcThemeMode::Light
            };
            let args = vec![if is_dark {
                "--dark".to_string()
            } else {
                "--light".to_string()
            }];
            let resolved = if let Ok(cur) = std::env::current_exe()
                && let Some(dir) = cur.parent()
                && dir.join("mako-finder.exe").exists()
            {
                dir.join("mako-finder.exe").to_string_lossy().into_owned()
            } else {
                "mako-finder.exe".to_string()
            };
            let existing_window = self
                .model
                .items()
                .iter()
                .find(|it| Self::is_finder(it))
                .and_then(|it| it.primary_window());
            spawn_open_or_launch_finder(
                DockMessage::OpenAt { path: initial_dir },
                ipc_mode,
                resolved,
                args,
                DockLaunchTrace::begin(),
                existing_window,
                window.focus_return(),
            );
        }

        fn apply_appearance(&mut self, appearance: Appearance, window: &mut LayeredDockWindow) {
            let appearance_changed = self.appearance != appearance;
            let previous_dark = self.appearance.interface.dark(self.os_dark);
            let now_dark = appearance.interface.dark(self.os_dark);
            let next_mode = appearance.glass_mode(self.os_dark);
            let previous_mode = self.theme.mode;
            let previous_hide = self.appearance.dock.hide_mode;
            let previous_dock = self.appearance.dock;
            let previous_buttons = self.appearance.window_buttons;
            let previous_shortcuts = shortcut_config(&self.appearance);
            let previous_appearance = self.appearance;
            if self.appearance != appearance {
                let spoken = |of: &Appearance| of.menu_bar.language.resolve(self.system_lang);
                let language = spoken(&appearance);
                let language_changed = spoken(&self.appearance) != language;
                self.appearance = appearance;
                self.ui.set_reduced_motion(
                    appearance.reduce_motion || platform_windows::system_prefers_reduced_motion(),
                );
                if let DockRole::Main(main) = &mut self.role {
                    main.window_animator.apply_settings(appearance.animations);
                    platform_windows::window_rules::apply_preferences(appearance.windows);
                    self.settings_save_after = Some(Instant::now() + Duration::from_millis(180));
                    // Whoever changed it (Settings, the Dock's menu, the top bar), open
                    // Calendar and Activity Monitor follow: theme, accent, glass and language.
                    spawn_notify_calendar(appearance);
                    spawn_notify_notes(appearance);
                    spawn_notify_calculator(appearance);
                    spawn_notify_activity(appearance);
                    spawn_notify_media(appearance);
                    if let Some(desktop) = &main.desktop {
                        desktop.apply(appearance);
                    }
                    if language_changed {
                        spawn_notify_finder_language(language);
                    }
                }
            }
            if previous_dock.launcher_icon != appearance.dock.launcher_icon && self.is_main() {
                let pinned = self.model.pinned_with_launcher(appearance.dock.launcher_icon);
                self.take_pinned(pinned, window);
                self.pins_changed();
            }
            if previous_dock.app_icons != appearance.dock.app_icons {
                platform_windows::app_icons::show(appearance.dock.app_icons);
                self.ensure_all_icons(true);
            }
            let theme = dock_theme(appearance, self.os_dark);
            if let Some(names) = self.names.as_ref().filter(|_| appearance_changed || self.theme != theme) {
                names.set_look(AlertLook {
                    appearance,
                    theme: theme.clone(),
                });
            }
            if let DockRole::Main(main) = &mut self.role {
                // Alarm banners, the System HUD, and the Window Switcher dress as the Dock does.
                if appearance_changed || self.theme != theme {
                    let look = AlertLook {
                        appearance,
                        theme: theme.clone(),
                    };
                    if let Some(alerts) = &main.alerts {
                        alerts.set_look(look.clone());
                    }
                    if let Some(hud) = &main.hud {
                        hud.set_look(look.clone());
                    }
                    if let Some(switcher) = &main.switcher {
                        switcher.set_look(look.clone());
                    }
                    if let Some(mission) = &main.mission_control {
                        mission.set_look(look.clone());
                    }
                    main.sync_island(look, window.capture_source());
                }
                if previous_dock.show_window_switcher != appearance.dock.show_window_switcher
                    && let Some(switcher) = &main.switcher
                {
                    switcher.set_enabled(appearance.dock.show_window_switcher);
                }
                let next_shortcuts = shortcut_config(&appearance);
                if previous_shortcuts != next_shortcuts && main.smoke_test_ms.is_none() {
                    SystemShortcuts::sync(&mut main.system_shortcuts, window.hwnd(), next_shortcuts);
                }
                if previous_appearance.clipboard != appearance.clipboard
                    && let Some(clipboard) = &main.clipboard
                {
                    clipboard.set_rules(appearance.clipboard);
                }
                if main.smoke_test_ms.is_none() {
                    platform_windows::file_dialogs::follow(appearance.defaults.finder_in_every_app);
                }
                let emojis = |of: &Appearance| (of.defaults.emoji_win_dot, of.defaults.emoji_noto);
                if appearance.defaults.emoji_win_dot
                    && emojis(&previous_appearance) != emojis(&appearance)
                    && main.smoke_test_ms.is_none()
                {
                    prepare_emoji_picker(appearance.defaults.emoji_noto);
                }
                if previous_dock.show_window_tiling != appearance.dock.show_window_tiling {
                    main.tiling_hotkeys = if appearance.dock.show_window_tiling {
                        Some(TilingHotkeysGuard::register(window.hwnd()))
                    } else {
                        None
                    };
                }
                if previous_buttons.on_the_left == appearance.window_buttons.on_the_left {
                    if let Some(strips) = main.title_strips.as_ref().filter(|_| appearance_changed) {
                        strips.apply(appearance.window_buttons, strip_look(appearance, self.os_dark));
                    }
                } else {
                    main.title_strips = TitleStripService::start(
                        appearance.window_buttons,
                        strip_look(appearance, self.os_dark),
                        main.strip_tx.clone(),
                        main.wake,
                    );
                }
                main.menu_styler.set_dark_mode(now_dark);
                if previous_dark != now_dark && main.dynamic_wallpaper {
                    let chosen = if now_dark {
                        main.dark_wallpaper.clone()
                    } else {
                        main.light_wallpaper.clone()
                    };
                    if let Some(path) = chosen.filter(|p| !p.trim().is_empty()) {
                        let _ = std::thread::Builder::new()
                            .name("mako-dynamic-wallpaper".into())
                            .spawn(move || {
                                let _ = apply_desktop_wallpaper(std::path::Path::new(&path));
                            });
                    }
                }
                for other in &main.others {
                    other.tell(DockNote::Appearance {
                        appearance: Box::new(appearance),
                        os_dark: self.os_dark,
                    });
                }
            }
            if self.theme != theme {
                // Settings -> Desktop & Dock: the window is already sized for any icon size and
                // magnification (`canvas_theme`), so only the reserved screen strip follows.
                let resized = self.theme.base_icon_size != theme.base_icon_size
                    || self.theme.edge_gap != theme.edge_gap;
                self.theme = theme;
                if resized {
                    self.apply_appbar_if_enabled();
                }
                window.set_context_menu_theme(&self.theme);
                self.render_and_present(window);
                if !self.top_bar.is_empty() {
                    self.top_bar
                        .present_all(&self.theme, self.battery, &self.network);
                }
            }
            if previous_hide != self.appearance.dock.hide_mode {
                self.apply_hide_mode(window);
            }
            self.apply_menu_bar(appearance.menu_bar.beside(&appearance.island), window);
            let dock = self.appearance.dock;
            if previous_dock.displays != dock.displays {
                self.reconcile_other_docks(window);
            }
            if previous_dock.position != dock.position {
                self.ui.set_position(dock.position);
                self.apply_appbar_if_enabled();
                self.refresh_geometry_and_buffers();
                if !window.is_hidden() {
                    self.render_and_present(window);
                }
                self.look_for_cover();
                self.update_visibility(window);
            }
            if previous_dock.show_recents != dock.show_recents {
                let windows = self.my_windows();
                let shell_pid = self.shell_pid;
                if self.update_model(|m| m.set_show_recents(dock.show_recents, &windows, shell_pid))
                {
                    self.show_row_change(window);
                }
            }
            if previous_dock.minimize_into_app_icon != dock.minimize_into_app_icon {
                // The windows already minimized leave their tiles for their apps' icons, or
                // come out of them into tiles.
                let windows = self.my_windows();
                let shell_pid = self.shell_pid;
                if self.update_model(|m| {
                    m.set_minimize_into_app_icon(dock.minimize_into_app_icon, &windows, shell_pid)
                }) {
                    self.show_row_change(window);
                }
            }
            if (previous_dock.displays, previous_dock.apps_scope)
                != (dock.displays, dock.apps_scope)
                && self.refresh_windows()
            {
                self.show_row_change(window);
            }

            if self.is_main() {
                spawn_notify_finder(self.appearance);
                let dark_changed = previous_mode.is_dark() != next_mode.is_dark();
                let ipc_mode = if self.theme.mode.is_dark() {
                    IpcThemeMode::Dark
                } else {
                    IpcThemeMode::Light
                };
                if dark_changed {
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
        }

        /// How tall a strip the Dock reserves at the bottom of its monitor.
        fn reserved_height(theme: &DockTheme) -> i32 {
            (theme.base_icon_size + theme.pill_padding_y * 2.0 + 18.0 + theme.raised()).ceil() as i32
        }

        /// Only a Dock that never hides keeps its strip of the screen (maximized windows stop
        /// above it, as on macOS); a hiding one leaves the whole display to the windows.
        fn reserves(&self) -> bool {
            self.appearance.dock.hide_mode.reserves()
        }

        fn apply_appbar_if_enabled(&mut self) {
            self.appbar.set_edge(AppBarEdge::from(self.dock_position()));
            if self.reserves() {
                let _ = self
                    .appbar
                    .reserve(Self::reserved_height(&self.theme), self.monitor.screen_rect);
                self.set_monitor(self.read_monitor());
            } else {
                self.set_monitor(self.read_monitor());
            }
        }

        /// The hide mode changed: take or give back the Dock's strip, move the Dock to where it
        /// now sits, and follow the new rule.
        fn apply_hide_mode(&mut self, window: &mut LayeredDockWindow) {
            if self.reserves() {
                self.apply_appbar_if_enabled();
            } else if self.appbar.reserved().is_some() {
                self.appbar.release();
                self.set_monitor(self.read_monitor());
            }
            self.refresh_geometry_and_buffers();
            if !window.is_hidden() {
                self.render_and_present(window);
            }
            self.look_for_cover();
            self.update_visibility(window);
        }

        /// Puts the Dock, its edge strip and the top bars back above the apps when Windows let
        /// one above them (`platform_windows`'s `z_order`): under an app the strip no longer
        /// feels the pointer, and the Dock would come back behind it. Plain reads unless it
        /// happened.
        fn keep_on_top(&self, window: &LayeredDockWindow) {
            let dock = window.keep_on_top();
            let edge = self.edge.as_ref().is_some_and(EdgeTrigger::keep_on_top);
            let bars = self.top_bar.keep_on_top();
            if dock || edge || bars {
                diag_log(&format!(
                    "z-order: an app was above Mako's always-on-top windows at {:?} (dock \
                     {dock}, edge strip {edge}, top bars {bars}); back on top",
                    self.monitor.screen_rect
                ));
            }
        }

        /// Looks again at what lies over the Dock and at full-screen apps on its display.
        fn look_for_cover(&mut self) {
            let full_screen = full_screen_window(self.monitor.screen_rect, self.full_screen);
            if full_screen != self.full_screen {
                // Each display decides for itself: this says which one, and for which window.
                diag_log(&format!(
                    "full screen on {:?}: {:?} {:?} (was {:?})",
                    self.monitor.screen_rect,
                    full_screen,
                    full_screen_class(full_screen),
                    self.full_screen
                ));
            }
            self.full_screen = full_screen;
            self.covered = self.appearance.dock.hide_mode == DockHideMode::WhenCovered
                && !self.rest_glass.is_empty()
                && windows_cover(self.rest_glass);
            if let DockRole::Main(main) = &self.role
                && let Some(island) = &main.island
            {
                island.look_behind();
            }
        }

        /// Feeds what the Dock knows to its hide rule and follows the answer: slides away or
        /// back, and puts up or takes down the edge strip. Cheap: no system calls unless
        /// something changes.
        fn update_visibility(&mut self, window: &mut LayeredDockWindow) {
            let anchor = self.anchor();
            let mode = match self.hold {
                DockHold::Show => DockHideMode::Never,
                DockHold::Hide => DockHideMode::Always,
                DockHold::Auto => self.appearance.dock.hide_mode,
            };
            // Only a hiding Dock cares where the pointer is off its strip.
            let near_edge = mode != DockHideMode::Never
                && self.full_screen.is_none()
                && pointer_near_edge(
                    anchor,
                    (NEAR_EDGE_DIPS * self.monitor.dpi_scale).round() as i32,
                    self.dock_position(),
                );
            let input = VisibilityInput {
                mode,
                full_screen: self.full_screen.is_some(),
                covered: self.covered,
                over_dock: self.is_hovering,
                at_edge: self.at_edge,
                near_edge,
                reveal_delay: self.appearance.dock.reveal_delay(),
                receiving: self.icon_targets.receiving(self.monitor.screen_rect),
                engaged: self.pressed
                    || self.external_drag_over
                    || window.popup_of_the_dock()
                    || launcher_open_on(self.monitor.screen_rect),
            };
            let now = self.clock.elapsed();
            let state = self.visibility.update(input, now);
            if launcher_open_on(self.monitor.screen_rect) {
                self.came_for_launcher = true;
            } else if state.shown {
                // It stays up without the launcher: a later full-screen app is another matter.
                self.came_for_launcher = false;
            }
            if state.wake_at != self.visibility_wake {
                // A delay of the rule runs out exactly then, not at the next heartbeat.
                self.visibility_wake = state.wake_at;
                window.wake_in(state.wake_at.map(|at| at.saturating_sub(now)));
            }
            // The strip only calls a hidden Dock back. Over a shown one it would sit on top of
            // the Dock's own reach to the edge and take the pointer off it (the magnification
            // would drop as if the Dock were leaving); there the pointer near the edge
            // (`near_edge`) and on the Dock (`over_dock`) hold it.
            let strip = state.edge_trigger && !state.shown;
            let pos = self.dock_position();
            if let Some(edge) = &mut self.edge {
                if strip {
                    edge.place(edge_strip(anchor, pos));
                }
                edge.set_shown(strip);
            }
            if !strip {
                self.at_edge = false;
            }
            let hide = !state.shown;
            if hide == self.slide.is_hidden() {
                return;
            }
            let came_for_launcher = std::mem::take(&mut self.came_for_launcher);
            if hide && input.full_screen && !came_for_launcher {
                // A full-screen app took the display: gone at once, never sliding over it. (With
                // the launcher it came up over one, and slides away with it.)
                self.slide = DockSlide::hidden();
                self.render_and_present(window);
                window.set_hidden(true);
                return;
            }
            self.slide.set_hidden(hide);
            if !hide {
                // Shown again (still slid away, it comes in from the edge), and clickable now.
                window.set_hidden(false);
                self.keep_on_top(window);
                self.install_reveal_hit_region(window);
                if let Some(at) = self.reveal_trace {
                    diag_log(&format!(
                        "dock reveal: sliding in and clickable {} ms after the pointer reached \
                         the edge",
                        at.elapsed().as_millis()
                    ));
                }
            }
            self.wake_animation(window);
        }

        /// The pointer is on no icon any more, and there is no name over one: before a menu or a
        /// Stack opens too, which keep this thread until they are closed.
        fn leave_icons(&mut self) {
            self.ui.set_hover(None);
            self.hide_name();
        }

        fn hide_name(&mut self) {
            if let Some(names) = &mut self.names {
                names.hide();
            }
        }

        /// The icon to name: whether it is a utility, which, and where on the screen it ends. There
        /// is none while the row is not at its place, or the icon is on its way somewhere else.
        fn named_icon(&self, window: &LayeredDockWindow) -> Option<(bool, usize, (f32, f32))> {
            let (x, y) = self.ui.hover().filter(|_| self.is_hovering)?;
            if self.ui.is_dragging()
                || self.slide.value() != 0.0
                || window.is_hidden()
                || window.context_menu_pending()
                || launcher_open_on(self.monitor.screen_rect)
            {
                return None;
            }
            let slot = DockUiState::named_at(&self.scene, x, y, self.theme.icon_gap)?;
            if slot.utility_index.is_none() && self.ui.is_bouncing(slot.item_index) {
                return None;
            }
            let (px, py) = self.scene.name_point(slot);
            let at = (self.window_rect.x as f32 + px, self.window_rect.y as f32 + py);
            let utility = slot.utility_index;
            Some((utility.is_some(), utility.unwrap_or(slot.item_index), at))
        }

        /// The name of the icon the pointer is on stands over it, wherever it is magnified to.
        fn sync_name(&mut self, window: &LayeredDockWindow) {
            let Some((utility, index, at)) = self.named_icon(window) else {
                self.hide_name();
                return;
            };
            let name = if utility {
                self.model.utilities().get(index).map(|it| &it.display_name)
            } else {
                self.model.items().get(index).map(|it| {
                    let named = !it.display_name.trim().is_empty();
                    if named { &it.display_name } else { &it.app_id }
                })
            }
            .map_or("", |name| name.trim());
            if name.is_empty() {
                self.hide_name();
                return;
            }
            let of = |r: ScreenRect| RectF::new(r.x as f32, r.y as f32, r.width as f32, r.height as f32);
            let (display, scale) = (self.monitor.screen_rect, self.monitor.dpi_scale);
            let stage = name_stage(&self.scene, &self.theme, of(self.window_rect), of(display), scale);
            let stage = NameStage {
                rect: ScreenRect::new(
                    stage.x as i32,
                    stage.y as i32,
                    stage.width as i32,
                    stage.height as i32,
                ),
                display,
                scale,
                position: self.dock_position(),
            };
            if self.names.is_none() {
                self.names = DockNameService::start(AlertLook {
                    appearance: self.appearance,
                    theme: self.theme.clone(),
                });
            }
            if let Some(names) = &mut self.names {
                names.show(name, at, stage, || window.capture_source());
            }
        }

        /// What the pointer at `(x, y)` (canvas pixels) is on. A Dock sliding back in is
        /// clickable where it is drawn and where it comes to rest, so it never waits for its
        /// slide to end.
        fn hit_at(&self, x: f32, y: f32) -> HitResult {
            let offset = if self.slide.is_hidden() {
                0.0
            } else {
                self.slide_px
            };
            DockUiState::hit_test_arriving(&self.scene, x, y, offset)
        }
    }

    impl DockApp {
        fn handle_event(&mut self, window: &mut LayeredDockWindow, event: DockWindowEvent) {
            if let DockRole::Main(main) = &self.role {
                main.sentinel.beat();
            }

            match event {
                DockWindowEvent::HeartbeatTick => {
                    // Delays running out, a Dock menu closing: the rule itself is cheap.
                    self.update_visibility(window);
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
                    if let DockRole::Main(main) = &self.role
                        && let Some(ms) = main.smoke_test_ms
                        && self.started_at.elapsed() >= Duration::from_millis(ms)
                    {
                        self.top_bar.destroy_all();
                        window.request_quit();
                    } else if self.top_bar.any_hiding(&self.menu_bar_cfg)
                        && self.top_bar.poll_peek(
                            &self.menu_bar_cfg,
                            self.pending_modal.is_some(),
                        )
                    {
                        self.wake_animation(window);
                    }
                }
                // The right-click dropped the hover for its menu, which opens once the top-bar
                // panel it was asked for over has closed: the icons stay relaxed meanwhile.
                DockWindowEvent::MouseMove(..) if window.context_menu_pending() => {}
                DockWindowEvent::MouseMove(lx, ly) => {
                    // Coalesce high-frequency mouse moves (125–1000 Hz) into DwmFlush VSync ticks
                    // instead of choking the message queue, EXCEPT render Frame #1 immediately on
                    // idle wake so the very first hover frame has 0 ms startup latency!
                    let entered = !self.is_hovering;
                    self.is_hovering = true;
                    if entered {
                        if let Some(at) = self.reveal_trace {
                            diag_log(&format!(
                                "dock reveal: pointer on the Dock {} ms after it reached the \
                                 edge, {:.1} px from rest",
                                at.elapsed().as_millis(),
                                self.slide_px
                            ));
                        }
                        self.update_visibility(window);
                    }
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
                    self.update_visibility(window);
                    self.leave_icons();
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

                    let was_sliding = !self.slide.settled();
                    let sliding = self.slide.step(dt);
                    if was_sliding
                        && !sliding
                        && self.slide.value() == 0.0
                        && let Some(at) = self.reveal_trace
                    {
                        diag_log(&format!(
                            "dock reveal: in place {} ms after the pointer reached the edge",
                            at.elapsed().as_millis()
                        ));
                    }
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
                    ) || sliding;
                    // Only the Dock's own motion renders it: a tick that only the menu bar or a
                    // window settle needs leaves a still Dock alone.
                    // Off the screen, as an app jumps in a hidden Dock, nobody sees it: what it looks
                    // like by then is drawn as it comes back.
                    if window.is_hidden()
                        || platform_windows::trial::aside(platform_windows::trial::Part::Dock)
                    {
                        self.dock_frame_owed = true;
                    } else if dock_needs_frame(
                        dock_moving,
                        self.dock_was_moving,
                        std::mem::take(&mut self.dock_frame_owed),
                    ) {
                        self.render_and_present(window);
                    }
                    if self.dock_was_moving != dock_moving {
                        self.dock_was_moving = dock_moving;
                        window.set_drawn_each_tick(dock_moving);
                    }
                    let bar_moving =
                        self.top_bar
                            .step_and_present(dt, &self.theme, self.battery, &self.network);
                    let settle_moving = self.window_settle.step();
                    let still_moving = dock_moving || bar_moving || settle_moving;
                    let work_us = now.elapsed().as_micros() as u64;
                    self.anim_telemetry.record(now, work_us, window.tick_clock());
                    // A tick that leaves a still Dock alone shows nothing new, and is no loss.
                    if dock_moving && let Some(shown) = window.last_shown_frame() {
                        self.anim_telemetry.shown.saw(shown);
                    } else {
                        self.anim_telemetry.shown.last = None;
                        self.anim_telemetry.shown.begun = false;
                    }
                    if !still_moving {
                        self.is_animating = false;
                        window.set_animating(false);
                        // The frame just presented was still an animating one, so it skipped the
                        // genie targets: publish the settled layout now (an app that just opened
                        // or closed moved the icons).
                        if !self.is_hovering {
                            self.sync_icon_targets(window);
                        }
                        if window.has_gpu_glass() {
                            self.install_gpu_hit_region(window, true);
                            // A frame that came while animating is drawn now.
                            let _ = window.present_gpu_backdrop();
                        }
                        self.anim_telemetry.finish(window.has_gpu_glass(), window.take_unshown_frames());
                        if self.slide.value() == 0.0 {
                            // Back and still (hover included): the log of this reveal ends.
                            self.reveal_trace = None;
                        }
                        if self.slide.is_hidden() && self.slide.settled() {
                            // Slid all the way off: off the screen too, so it costs nothing.
                            window.set_hidden(true);
                        }
                    }
                }
                DockWindowEvent::LiveFrameReady => {
                    // While the Dock renders on ticks they present the backdrop; while only the
                    // menu bar animates, the Dock's glass still follows what lies behind it.
                    if (!self.is_animating || !self.dock_was_moving)
                        && let Err(error) = window.present_gpu_backdrop()
                    {
                        diag_log(&error.to_string());
                    }
                }
                DockWindowEvent::LeftPress(lx, ly) => {
                    self.pressed = true;
                    self.over_launcher = self.pressing_over_launcher.take() || launcher_open();
                    // macOS: the held-down icon is drawn darker, at once, and nothing moves.
                    match self.hit_at(lx, ly) {
                        HitResult::Item(idx) => {
                            self.pressed_app_id =
                                self.model.items().get(idx).map(|it| it.app_id.clone());
                            self.pressed_stack_id = None;
                            self.ui.set_pressed(Some(idx));
                            self.wake_animation(window);
                            self.render_and_present(window);
                        }
                        HitResult::Utility(u) => {
                            self.pressed_app_id = None;
                            self.pressed_stack_id = match self.model.utilities().get(u) {
                                Some(it) if matches!(it.kind, DockUtilityKind::Stack(_)) => {
                                    Some(it.id.clone())
                                }
                                _ => None,
                            };
                            self.ui.set_pressed_utility(Some(u));
                            self.wake_animation(window);
                            self.render_and_present(window);
                        }
                        _ => {
                            self.pressed_app_id = None;
                            self.pressed_stack_id = None;
                        }
                    }
                }
                DockWindowEvent::LeftRelease => {
                    self.pressed = false;
                    self.pressed_app_id = None;
                    self.pressed_stack_id = None;
                    self.update_visibility(window);
                    self.ui.set_pressed(None);
                    self.wake_animation(window);
                }
                DockWindowEvent::DragStart {
                    origin_x,
                    origin_y,
                    x,
                    y,
                } => {
                    let canvas = (
                        self.window_rect.width as u32,
                        self.window_rect.height as u32,
                    );
                    let idx = self
                        .pressed_app_id
                        .as_deref()
                        .and_then(|id| self.model.index_of(id))
                        .or_else(|| match self.hit_at(origin_x, origin_y) {
                            HitResult::Item(i) => Some(i),
                            _ => None,
                        });
                    self.leave_icons();
                    if let Some(idx) = idx {
                        if self.ui.begin_drag(
                            idx,
                            (x, y),
                            self.model.items(),
                            self.model.pinned_count(),
                            self.model.has_separator(),
                            &self.theme,
                            canvas,
                        ) {
                            self.wake_animation(window);
                            self.render_and_present(window);
                        }
                    } else {
                        let stack_u = self
                            .pressed_stack_id
                            .as_deref()
                            .and_then(|id| self.model.utility_index_of(id))
                            .or_else(|| self.utility_stack_at(origin_x, origin_y).map(|(u, _)| u));
                        if let Some(u) = stack_u
                            && self.ui.begin_utility_drag(
                                u,
                                (x, y),
                                self.model.items(),
                                self.model.pinned_count(),
                                self.model.has_separator(),
                                &self.theme,
                                canvas,
                            )
                        {
                            self.wake_animation(window);
                            self.render_and_present(window);
                        }
                    }
                }
                DockWindowEvent::DragMove(lx, ly) => {
                    if !self.ui.is_dragging() {
                        return;
                    }
                    let canvas = (
                        self.window_rect.width as u32,
                        self.window_rect.height as u32,
                    );
                    self.ui.update_drag(
                        (lx, ly),
                        self.model.items(),
                        self.model.pinned_count(),
                        self.model.has_separator(),
                        &self.theme,
                        canvas,
                    );
                    let just_woke = !self.is_animating;
                    self.wake_animation(window);
                    if just_woke {
                        self.ui.step(
                            1.0 / 120.0,
                            self.model.items(),
                            self.model.pinned_count(),
                            self.model.has_separator(),
                            &self.theme,
                            canvas,
                        );
                        self.render_and_present(window);
                    }
                }
                DockWindowEvent::DragEnd => {
                    let canvas = (
                        self.window_rect.width as u32,
                        self.window_rect.height as u32,
                    );
                    self.is_hovering = false;
                    self.leave_icons();
                    let outcome = self.ui.finish_drag(
                        self.model.items(),
                        self.model.pinned_count(),
                        self.model.has_separator(),
                        &self.theme,
                        canvas,
                    );
                    let mut stacks_dirty = false;
                    let pins_changed = match outcome {
                        DockDragOutcome::Cancelled => false,
                        DockDragOutcome::MovePinned { app_id, to } => self.update_model(|m| {
                            m.index_of(&app_id)
                                .is_some_and(|from| m.move_pinned(from, to))
                        }),
                        DockDragOutcome::PinAt { app_id, to } => self.update_model(|m| {
                            m.index_of(&app_id)
                                .is_some_and(|from| m.pin_item_at(from, to))
                        }),
                        DockDragOutcome::MoveUnpinned { app_id, to } => {
                            self.update_model(|m| {
                                m.index_of(&app_id)
                                    .is_some_and(|from| m.move_unpinned(from, to))
                            });
                            false
                        }
                        DockDragOutcome::Unpin { app_id } => self.update_model(|m| {
                            m.index_of(&app_id).is_some_and(|idx| m.unpin_item(idx))
                        }),
                        DockDragOutcome::MoveStack { stack_id, to } => {
                            if let Some(from) = self
                                .model
                                .stacks()
                                .iter()
                                .position(|s| s.id.eq_ignore_ascii_case(&stack_id))
                                && self.model.move_stack(from, to)
                            {
                                stacks_dirty = true;
                            }
                            false
                        }
                        DockDragOutcome::UnpinStack { stack_id } => {
                            if self.model.unpin_stack(&stack_id) {
                                stacks_dirty = true;
                            }
                            false
                        }
                    };
                    if pins_changed {
                        self.pins_changed();
                    }
                    if stacks_dirty {
                        self.stacks_changed(window);
                    }
                    self.wake_animation(window);
                    self.render_and_present(window);
                }
                DockWindowEvent::DragCancel => {
                    let canvas = (
                        self.window_rect.width as u32,
                        self.window_rect.height as u32,
                    );
                    self.is_hovering = false;
                    self.leave_icons();
                    if self.ui.cancel_drag(
                        self.model.items(),
                        self.model.pinned_count(),
                        self.model.has_separator(),
                        &self.theme,
                        canvas,
                    ) {
                        self.wake_animation(window);
                        self.render_and_present(window);
                    }
                }
                DockWindowEvent::TrashNotify => {
                    if let DockRole::Main(main) = &self.role
                        && let Some(monitor) = &main.trash_monitor
                    {
                        monitor.request_refresh();
                    }
                }
                DockWindowEvent::TrashReady => {
                    let status = if let DockRole::Main(main) = &self.role
                        && let Some(monitor) = &main.trash_monitor
                    {
                        Some(monitor.take_latest())
                    } else {
                        None
                    };
                    if let Some(status) = status {
                        self.apply_trash_status(status.is_full, status.item_count, window);
                    }
                }
                DockWindowEvent::ExternalDragOver {
                    local_x,
                    local_y,
                    has_files,
                    has_dirs: _,
                } => {
                    let entered = !self.external_drag_over;
                    self.external_drag_over = true;
                    if entered {
                        self.update_visibility(window);
                    }
                    let target_util = if has_files {
                        self.utility_drop_target_at(local_x, local_y)
                    } else {
                        None
                    };
                    self.ui.set_drop_hover_utility(target_util);
                    let canvas = (
                        self.window_rect.width as u32,
                        self.window_rect.height as u32,
                    );
                    self.ui.update_targets(
                        self.model.items(),
                        self.model.pinned_count(),
                        self.model.has_separator(),
                        &self.theme,
                        canvas,
                    );
                    if self.ui.is_animating() {
                        self.wake_animation(window);
                    }
                }
                DockWindowEvent::ExternalDragLeave => {
                    self.external_drag_over = false;
                    self.ui.set_drop_hover_utility(None);
                    self.update_visibility(window);
                    let canvas = (
                        self.window_rect.width as u32,
                        self.window_rect.height as u32,
                    );
                    self.ui.update_targets(
                        self.model.items(),
                        self.model.pinned_count(),
                        self.model.has_separator(),
                        &self.theme,
                        canvas,
                    );
                    if self.ui.is_animating() {
                        self.wake_animation(window);
                    }
                }
                DockWindowEvent::ExternalFilesDropped {
                    local_x,
                    local_y,
                    paths,
                    copy,
                } => {
                    self.external_drag_over = false;
                    self.ui.set_drop_hover_utility(None);
                    self.update_visibility(window);
                    if self.utility_trash_index_at(local_x, local_y).is_some() {
                        self.trash_files(paths, window);
                    } else if let Some((_, stack)) = self.utility_stack_at(local_x, local_y) {
                        let dest = PathBuf::from(&stack.path);
                        spawn_drop_paths_into_folder(paths, dest, copy, window.hwnd());
                    } else if let HitResult::Item(idx) = self.hit_at(local_x, local_y)
                        && let Some(item) = self.model.items().get(idx).cloned()
                    {
                        if Self::is_finder(&item) {
                            if let Some(dir) = paths.iter().find(|p| p.is_dir()) {
                                self.open_finder_at(dir.clone());
                            } else if let Some(parent) =
                                paths.first().and_then(|p| p.parent()).map(PathBuf::from)
                            {
                                self.open_finder_at(parent);
                            }
                        } else if !item.is_launcher() && !item.exec.trim().is_empty() {
                            let mut args = item.args.clone();
                            args.extend(
                                paths
                                    .into_iter()
                                    .map(|p| p.to_string_lossy().into_owned()),
                            );
                            if self.appearance.dock.animate_launch {
                                self.ui.start_launch_bounce(idx);
                                self.wake_animation(window);
                            }
                            spawn_launch_app(
                                item.exec,
                                args,
                                DockLaunchTrace::begin(),
                                window.focus_return(),
                            );
                        }
                    } else if matches!(self.hit_at(local_x, local_y), HitResult::PillBackground) {
                        let mut added = false;
                        for path in paths {
                            if path.is_dir()
                                && let Some(stack) =
                                    PinnedStack::from_folder_path(&path.to_string_lossy())
                                && self.model.pin_stack(stack)
                            {
                                added = true;
                            }
                        }
                        if added {
                            self.stacks_changed(window);
                        }
                    }
                    let canvas = (
                        self.window_rect.width as u32,
                        self.window_rect.height as u32,
                    );
                    self.ui.update_targets(
                        self.model.items(),
                        self.model.pinned_count(),
                        self.model.has_separator(),
                        &self.theme,
                        canvas,
                    );
                    if self.ui.is_animating() {
                        self.wake_animation(window);
                    }
                }
                DockWindowEvent::StackIconReady => {
                    let ready = self.stack_previews.drain_ready();
                    if !ready.is_empty() {
                        for (stack_id, bmp) in ready {
                            self.icons.set_custom_icon(stack_id, bmp);
                        }
                        self.ensure_all_icons(true);
                        if !window.is_hidden() {
                            self.render_and_present(window);
                        }
                    }
                }
                DockWindowEvent::StackFolderPicked => {
                    let picked = self
                        .picked_stack_folder
                        .lock()
                        .ok()
                        .and_then(|mut slot| slot.take());
                    if let Some(path) = picked
                        && path.is_dir()
                        && let Some(stack) = PinnedStack::from_folder_path(&path.to_string_lossy())
                        && self.model.pin_stack(stack)
                    {
                        self.stacks_changed(window);
                    }
                }
                DockWindowEvent::StackChanged => {
                    self.stack_previews
                        .request_for_stacks(self.model.stacks());
                }
                DockWindowEvent::StackPanelFinished {
                    stack_id,
                    outcome,
                    view_mode_changed,
                } => {
                    if let Some(mode) = view_mode_changed
                        && self
                            .model
                            .update_stack_options(&stack_id, None, None, Some(mode))
                    {
                        self.stacks_changed(window);
                    }
                    match outcome {
                        PanelOutcome::OpenFinderFolder(path) => {
                            self.open_folder_preferred(PathBuf::from(path));
                        }
                        PanelOutcome::LaunchApp(path) => {
                            open_shell_target(&path);
                        }
                        PanelOutcome::RemoveStack(id) => {
                            if self.model.unpin_stack(&id) {
                                self.stacks_changed(window);
                            }
                        }
                        PanelOutcome::Closed
                        | PanelOutcome::ScrubTo(_)
                        | PanelOutcome::NavigateHorizontal(_)
                        | PanelOutcome::SpotlightAction(_)
                        | PanelOutcome::Power(_) => {}
                    }
                }
                DockWindowEvent::LeftClick(lx, ly) => {
                    let trace = DockLaunchTrace::begin();
                    let over_launcher = std::mem::take(&mut self.over_launcher);
                    let hit = self.hit_at(lx, ly);
                    trace.record(format_args!(
                        "click received x={lx:.0} y={ly:.0} hit={hit:?}"
                    ));
                    if let Some(at) = self.reveal_trace {
                        diag_log(&format!(
                            "dock reveal: click on {hit:?} {} ms after the pointer reached the edge",
                            at.elapsed().as_millis()
                        ));
                    }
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
                        if item.is_launcher() {
                            // Open as the button went down, it is on its way back already.
                            if !over_launcher || launcher_open() {
                                self.is_hovering = false;
                                self.leave_icons();
                                self.wake_animation(window);
                                self.toggle_launcher(window);
                            }
                            return;
                        }
                        let is_finder = Self::is_finder(item);
                        let app_id = item.app_id.clone();
                        let focus_return = window.focus_return();
                        let finder_window = item.primary_window();
                        let icon_rect = self.icon_screen_rect(idx);
                        // One app at a time: the app opened from the Dock puts the others away,
                        // but not when this click minimizes it (it is in front).
                        let minimizes = finder_window.is_some_and(|win| {
                            let win = self.window_here(idx, win);
                            !over_launcher
                                && !self.tracker.is_window_minimized(win)
                                && is_active_window(win)
                        });
                        platform_windows::window_rules::dock_clicked(
                            &app_id,
                            minimizes,
                            &self.windows,
                            self.shell_pid,
                        );
                        if is_finder {
                            if finder_window.is_none() && self.appearance.dock.animate_launch {
                                // Not running yet: bounce until its window is up.
                                self.ui.start_launch_bounce(idx);
                                self.wake_animation(window);
                            }
                            if let Some(win_id) = finder_window {
                                let win_id = self.window_here(idx, win_id);
                                if self.tracker.is_window_minimized(win_id) {
                                    if self.try_restore(win_id, icon_rect, trace) {
                                        return;
                                    }
                                } else if !over_launcher && is_active_window(win_id) {
                                    self.minimize_into(win_id, icon_rect);
                                    return;
                                } else if self.try_activate(win_id, trace) {
                                    // Behind other windows: it comes forward as any app does
                                    // (where it was, without going back to its start folder).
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
                                DockMessage::OpenAt { path: initial_dir },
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
                                    if self.appearance.dock.animate_launch {
                                        self.ui.start_launch_bounce(idx);
                                        self.wake_animation(window);
                                    }
                                    spawn_launch_app(exec, args, trace, focus_return);
                                }
                                DockCommand::FocusOrToggleWindow(win_id) => {
                                    let win_id = self.window_here(idx, win_id);
                                    let minimized = self.tracker.is_window_minimized(win_id);
                                    let active = !minimized && !over_launcher && is_active_window(win_id);
                                    shell_diag(&format!(
                                        "dock click: app={app_id} win={:#x} minimized={minimized} active={active}",
                                        win_id.0
                                    ));
                                    // Genie: a minimized app pours back out of its icon, and
                                    // the active app is sucked into it; otherwise plain focus.
                                    if minimized {
                                        if !self.try_restore(win_id, icon_rect, trace) {
                                            self.tracker.focus_from_dock(win_id, trace);
                                        }
                                    } else if active {
                                        self.minimize_into(win_id, icon_rect);
                                    } else if !self.try_activate(win_id, trace) {
                                        self.tracker.focus_from_dock(win_id, trace);
                                    }
                                }
                                DockCommand::CloseWindow(win_id) => self.close_window(win_id),
                                DockCommand::PinChanged => self.pins_changed(),
                                DockCommand::ExitShell => self.shutdown_before_exit(window),
                            }
                        } else {
                            trace.record(format_args!(
                                "no command: item has no HWND or launch target"
                            ));
                            shell_diag(&format!(
                                "dock click: app={app_id} has no window and nothing to launch"
                            ));
                            focus_return.restore();
                        }
                    } else if let HitResult::Utility(u) = hit {
                        let util_kind = self.model.utilities().get(u).map(|it| it.kind.clone());
                        match util_kind {
                            Some(DockUtilityKind::Trash { .. }) => self.open_trash(),
                            Some(DockUtilityKind::Minimized { window: win_id, .. }) => {
                                // The window pours back out of its tile, whose slot closes.
                                self.restore_tile_window(win_id);
                            }
                            Some(DockUtilityKind::Stack(stack)) => {
                                let slot_opt = self
                                    .scene
                                    .icons
                                    .iter()
                                    .find(|s| s.utility_index == Some(u));
                                let (anchor_x, anchor_top_y) = match self.dock_position() {
                                    DockPosition::Bottom => (
                                        slot_opt.map_or(
                                            self.window_rect.x + lx.round() as i32,
                                            |slot| {
                                                self.window_rect.x
                                                    + slot.rect.center_x().round() as i32
                                            },
                                        ),
                                        self.window_rect.y + self.scene.pill_rect.y.floor() as i32,
                                    ),
                                    DockPosition::Left => (
                                        self.window_rect.x
                                            + self.scene.pill_rect.right().ceil() as i32
                                            + 12,
                                        slot_opt.map_or(
                                            self.window_rect.y + ly.round() as i32,
                                            |slot| {
                                                self.window_rect.y
                                                    + slot.rect.center_y().round() as i32
                                            },
                                        ),
                                    ),
                                    DockPosition::Right => (
                                        self.window_rect.x
                                            + self.scene.pill_rect.x.floor() as i32
                                            - 12,
                                        slot_opt.map_or(
                                            self.window_rect.y + ly.round() as i32,
                                            |slot| {
                                                self.window_rect.y
                                                    + slot.rect.center_y().round() as i32
                                            },
                                        ),
                                    ),
                                };
                                // Relax magnified Dock hover immediately per tidal-glass-liquid-ui
                                // so the Stack popover unfurls cleanly above the resting Dock pill.
                                self.is_hovering = false;
                                self.leave_icons();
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
                                window.queue_stack_popup(
                                    anchor_x,
                                    anchor_top_y,
                                    self.monitor.screen_rect,
                                    &self.theme,
                                    self.monitor.dpi_scale,
                                    stack,
                                    self.resolved_lang(),
                                );
                            }
                            None => {
                                window.focus_return().restore();
                            }
                        }
                    } else {
                        trace.record(format_args!("no command: click did not hit an app icon"));
                    }
                }
                DockWindowEvent::RightClick {
                    local_x,
                    local_y,
                    screen_x,
                    screen_y,
                } => {
                    let hit = self.hit_at(local_x, local_y);
                    let hit_idx = match hit {
                        HitResult::Item(idx) => Some(idx),
                        _ => None,
                    };
                    let hit_util = match hit {
                        HitResult::Utility(u) => Some(u),
                        _ => None,
                    };
                    let item_state = hit_idx
                        .and_then(|i| self.model.items().get(i))
                        .map(|it| (it.pinned, it.is_running()));
                    let item_is_recent = hit_idx
                        .and_then(|i| self.model.items().get(i))
                        .is_some_and(|it| it.is_recent);
                    let item_windows: Vec<ContextMenuWindowEntry> = hit_idx
                        .and_then(|i| self.model.items().get(i))
                        .map(|it| {
                            let all_windows = self.my_windows();
                            it.windows
                                .iter()
                                .filter_map(|&wid| {
                                    all_windows.iter().find(|w| w.id == wid).map(|w| {
                                        ContextMenuWindowEntry {
                                            id: w.id,
                                            title: w.title.clone(),
                                            app_name: it.display_name.clone(),
                                            is_focused: w.is_focused
                                                || it.active_window == Some(w.id),
                                            is_minimized: w.is_minimized,
                                        }
                                    })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    let (trash_state, stack_state) = match hit_util
                        .and_then(|u| self.model.utilities().get(u))
                        .map(|u| &u.kind)
                    {
                        Some(DockUtilityKind::Trash { is_full, .. }) => (Some(*is_full), None),
                        Some(DockUtilityKind::Stack(stack)) => (None, Some(stack.clone())),
                        Some(DockUtilityKind::Minimized { .. }) | None => (None, None),
                    };
                    let minimized_window =
                        hit_util.and_then(|u| self.model.minimized_window_at(u));

                    // Anchor strictly at a FIXED constant height above the Dock pill's resting top
                    // (never jumping higher when an icon is zoomed!), and smoothly relax Dock hover
                    // just like macOS so magnified icons settle cleanly out of the way.
                    let hit_slot = if let Some(u) = hit_util {
                        self.scene
                            .icons
                            .iter()
                            .find(|s| s.utility_index == Some(u))
                    } else if let Some(idx) = hit_idx {
                        self.scene
                            .icons
                            .iter()
                            .find(|s| s.utility_index.is_none() && s.item_index == idx)
                    } else {
                        None
                    };
                    let (anchor_x, anchor_top_y) = match self.dock_position() {
                        DockPosition::Bottom => (
                            hit_slot.map_or(screen_x, |slot| {
                                self.window_rect.x + slot.rect.center_x().round() as i32
                            }),
                            self.window_rect.y + self.scene.pill_rect.y.floor() as i32,
                        ),
                        DockPosition::Left => (
                            self.window_rect.x + self.scene.pill_rect.right().ceil() as i32 + 12,
                            hit_slot.map_or(screen_y, |slot| {
                                self.window_rect.y + slot.rect.center_y().round() as i32
                            }),
                        ),
                        DockPosition::Right => (
                            self.window_rect.x + self.scene.pill_rect.x.floor() as i32 - 12,
                            hit_slot.map_or(screen_y, |slot| {
                                self.window_rect.y + slot.rect.center_y().round() as i32
                            }),
                        ),
                    };

                    self.is_hovering = false;
                    self.leave_icons();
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

                    let menu_stack_id = stack_state.as_ref().map(|s| s.id.clone());
                    let menu_state = ContextMenuState {
                        item_state,
                        item_is_recent,
                        item_windows,
                        trash_state,
                        stack_state,
                        minimized_window,
                        item_shortcuts: hit_idx
                            .and_then(|i| self.model.items().get(i))
                            .map(|item| site_apps::shortcuts(&item.app_id))
                            .unwrap_or_default()
                            .into_iter()
                            .map(|(name, _)| name)
                            .collect(),
                        item_has_custom_icon: hit_idx
                            .and_then(|i| self.model.items().get(i))
                            .is_some_and(|item| custom_icons::has(&item.app_id)),
                        replace_taskbar: self.replace_taskbar,
                        autostart_enabled: is_autostart_enabled(),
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
                        self.menu_stack_id = menu_stack_id;
                    }
                }
                DockWindowEvent::ContextMenuSelected(action) => {
                    let hit_idx = self.menu_app_id.take().and_then(|id| {
                        self.model.items().iter().position(|item| item.app_id == id)
                    });
                    let hit_stack_id = self.menu_stack_id.take();
                    match action {
                        ContextMenuAction::FocusWindow(win_id) => {
                            self.window_picked_in_dock(win_id);
                            let trace = DockLaunchTrace::begin();
                            let icon_rect = hit_idx
                                .map(|idx| self.icon_screen_rect(idx))
                                .unwrap_or(self.window_rect);
                            if self.tracker.is_window_minimized(win_id) {
                                if !self.try_restore(win_id, icon_rect, trace) {
                                    self.tracker.activate_from_switcher(win_id, trace);
                                }
                            } else if !self.try_activate(win_id, trace) {
                                self.tracker.activate_from_switcher(win_id, trace);
                            }
                        }
                        ContextMenuAction::MinimizeWindow(win_id) => {
                            if !self.tracker.is_window_minimized(win_id) {
                                let icon_rect = hit_idx
                                    .map(|idx| self.icon_screen_rect(idx))
                                    .unwrap_or(self.window_rect);
                                self.minimize_into(win_id, icon_rect);
                            }
                        }
                        // App Exposé: the app's windows side by side, its minimized ones under them.
                        ContextMenuAction::ShowAllWindows => {
                            if let Some(idx) = hit_idx
                                && let Some(item) = self.model.items().get(idx)
                            {
                                let app = item
                                    .windows
                                    .iter()
                                    .find_map(|win| self.windows.iter().find(|info| info.id == *win))
                                    .map(shell_core::mission_control::app_key)
                                    .unwrap_or_else(|| item.app_id.to_ascii_lowercase());
                                self.mission_control(MissionRequest::AppWindows(Some(app)));
                            }
                        }
                        ContextMenuAction::MinimizeAllWindows => {
                            if let Some(idx) = hit_idx
                                && let Some(item) = self.model.items().get(idx).cloned()
                            {
                                let icon_rect = self.icon_screen_rect(idx);
                                let primary = item.primary_window();
                                for &win_id in &item.windows {
                                    if !self.tracker.is_window_minimized(win_id) {
                                        if Some(win_id) == primary {
                                            self.minimize_into(win_id, icon_rect);
                                        } else {
                                            self.tracker.minimize_window_async(win_id);
                                        }
                                    }
                                }
                            }
                        }
                        ContextMenuAction::CloseAllWindows => {
                            if let Some(idx) = hit_idx
                                && let Some(windows) =
                                    self.model.items().get(idx).map(|i| i.windows.clone())
                            {
                                for win_id in windows {
                                    self.close_window(win_id);
                                }
                            }
                        }
                        ContextMenuAction::OpenItem => {
                            if let Some(idx) = hit_idx
                                && let Some(item) = self.model.items().get(idx).cloned()
                                && !item.exec.trim().is_empty()
                            {
                                if item.is_launcher() {
                                    self.toggle_launcher(window);
                                    return;
                                }
                                if self.appearance.dock.animate_launch {
                                    self.ui.start_launch_bounce(idx);
                                    self.wake_animation(window);
                                }
                                platform_windows::window_rules::dock_clicked(
                                    &item.app_id,
                                    false,
                                    &self.windows,
                                    self.shell_pid,
                                );
                                spawn_launch_app(
                                    item.exec,
                                    item.args,
                                    DockLaunchTrace::begin(),
                                    window.focus_return(),
                                );
                            }
                        }
                        ContextMenuAction::SiteShortcut(which) => {
                            if let Some(idx) = hit_idx
                                && let Some(item) = self.model.items().get(idx).cloned()
                                && let Some((_, url)) =
                                    site_apps::shortcuts(&item.app_id).into_iter().nth(which)
                            {
                                if self.appearance.dock.animate_launch && !item.is_running() {
                                    self.ui.start_launch_bounce(idx);
                                    self.wake_animation(window);
                                }
                                spawn_launch_app(
                                    item.exec,
                                    shell_core::site_app_args_at(&item.app_id, &url),
                                    DockLaunchTrace::begin(),
                                    window.focus_return(),
                                );
                            }
                        }
                        ContextMenuAction::RemoveRecent => {
                            if let Some(idx) = hit_idx
                                && let Some(app_id) =
                                    self.model.items().get(idx).map(|i| i.app_id.clone())
                                && self.update_model(|m| m.remove_recent(&app_id))
                            {
                                if self.is_main() {
                                    self.save_config();
                                }
                                self.show_row_change(window);
                            }
                        }
                        ContextMenuAction::PinItem => {
                            if let Some(idx) = hit_idx
                                && self.model.pin_item(idx)
                            {
                                self.pins_changed();
                                self.ensure_all_icons(true);
                                self.refresh_geometry_and_buffers();
                                self.render_and_present(window);
                            }
                        }
                        ContextMenuAction::UnpinItem => {
                            if let Some(idx) = hit_idx
                                && self.model.unpin_item(idx)
                            {
                                self.pins_changed();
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
                                let win_id = self.window_here(idx, win_id);
                                self.close_window(win_id);
                            }
                        }
                        ContextMenuAction::RestoreWindow(win_id) => self.restore_tile_window(win_id),
                        ContextMenuAction::CloseOneWindow(win_id) => self.close_window(win_id),
                        ContextMenuAction::OpenTrash => self.open_trash(),
                        ContextMenuAction::EmptyTrash => {
                            self.empty_trash(window);
                        }
                        ContextMenuAction::StackSort(sort_by) => {
                            if let Some(id) = hit_stack_id
                                && self.model.update_stack_options(&id, Some(sort_by), None, None)
                            {
                                self.stacks_changed(window);
                            }
                        }
                        ContextMenuAction::StackDisplay(display_as) => {
                            if let Some(id) = hit_stack_id
                                && self
                                    .model
                                    .update_stack_options(&id, None, Some(display_as), None)
                            {
                                self.stacks_changed(window);
                            }
                        }
                        ContextMenuAction::StackView(view_mode) => {
                            if let Some(id) = hit_stack_id
                                && self
                                    .model
                                    .update_stack_options(&id, None, None, Some(view_mode))
                            {
                                self.stacks_changed(window);
                            }
                        }
                        ContextMenuAction::StackOpenInFinder => {
                            if let Some(id) = hit_stack_id
                                && let Some(path) =
                                    self.model.stack_by_id(&id).map(|s| PathBuf::from(&s.path))
                            {
                                self.open_folder_preferred(path);
                            }
                        }
                        ContextMenuAction::StackRemove => {
                            if let Some(id) = hit_stack_id
                                && self.model.unpin_stack(&id)
                            {
                                self.stacks_changed(window);
                            }
                        }
                        ContextMenuAction::AddFolderToDock => {
                            spawn_pick_stack_folder(
                                window.hwnd(),
                                Arc::clone(&self.picked_stack_folder),
                            );
                        }
                        ContextMenuAction::ChangeIcon => {
                            if let Some(item) = hit_idx.and_then(|i| self.model.items().get(i)) {
                                let name = if item.display_name.is_empty() {
                                    item.app_id.clone()
                                } else {
                                    item.display_name.clone()
                                };
                                custom_icons::spawn_change_icon(custom_icons::ChangeIconRequest {
                                    app_id: item.app_id.clone(),
                                    app_name: name,
                                    monitor_rect: self.monitor.screen_rect,
                                    dpi_scale: self.monitor.dpi_scale,
                                    theme: self.theme.clone(),
                                    lang: self.resolved_lang(),
                                    capture: window.capture_source(),
                                });
                            }
                        }
                        ContextMenuAction::RestoreIcon => {
                            if let Some(item) = hit_idx.and_then(|i| self.model.items().get(i)) {
                                custom_icons::spawn_restore_icon(item.app_id.clone());
                            }
                        }
                        ContextMenuAction::ToggleReplaceTaskbar => {
                            self.toggle_replace_taskbar(window);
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
                            match &self.role {
                                DockRole::Main(_) => {
                                    self.apply_appearance(appearance, window);
                                    spawn_notify_settings(appearance);
                                }
                                // The main Dock applies it everywhere and tells Settings.
                                DockRole::Other(link) => {
                                    link.ask(DockRequest::Appearance(appearance));
                                }
                            }
                        }
                        ContextMenuAction::OpenSettings => spawn_open_settings(),
                        ContextMenuAction::OpenLauncher => self.toggle_launcher(window),
                        ContextMenuAction::ExitShell => {
                            self.shutdown_before_exit(window);
                        }
                    }
                }
                DockWindowEvent::WindowsReady => {
                    let DockRole::Main(main) = &self.role else {
                        return;
                    };
                    let latest = main
                        .window_sync
                        .as_ref()
                        .and_then(AsyncWindowTracker::take_latest);
                    if let Some(windows) = latest {
                        let windows = Arc::new(windows);
                        if let Some(switcher) = &main.switcher {
                            switcher.update_windows(Arc::clone(&windows));
                        }
                        if let Some(mission) = &main.mission_control {
                            mission.update_windows(Arc::clone(&windows));
                        }
                        for other in &main.others {
                            other.tell(DockNote::Windows(Arc::clone(&windows)));
                        }
                        let newly_visible: Vec<isize> = if self.top_bar.is_empty() {
                            Vec::new()
                        } else {
                            windows
                                .iter()
                                .filter(|w| {
                                    w.is_visible
                                        && !w.is_minimized
                                        && !w.is_cloaked
                                        && w.pid != self.shell_pid
                                        && !self.windows.iter().any(|prev| {
                                            prev.id == w.id
                                                && prev.is_visible
                                                && !prev.is_minimized
                                                && !prev.is_cloaked
                                        })
                                })
                                .map(|w| w.id.0 as isize)
                                .collect()
                        };
                        self.windows = windows;
                        self.track_active_apps();
                        // One app at a time: another app in front puts the others away.
                        platform_windows::window_rules::front_may_have_changed(
                            &self.windows,
                            self.shell_pid,
                        );
                        if !newly_visible.is_empty() {
                            let (bars, monitors) = self.top_bar_settle_geometry();
                            let mut started = false;
                            // A new window Mako is putting in the middle is not settled too.
                            for hwnd_raw in newly_visible
                                .into_iter()
                                .filter(|raw| !platform_windows::window_rules::is_placing(*raw))
                            {
                                started |= self.window_settle.on_window_appeared(
                                    hwnd_raw,
                                    &bars,
                                    &monitors,
                                    self.shell_pid,
                                );
                            }
                            if started {
                                self.wake_bar_animation(window);
                            }
                        }
                        self.recheck_newly_shown_under_top_bar(window);
                        if self.refresh_windows() {
                            if self.ui.is_animating() {
                                self.wake_animation(window);
                            }
                            self.render_and_present(window);
                        }
                        if !self.pinned_tray_keys.is_empty()
                            && self.menu_bar_cfg.enabled
                            && self.menu_bar_cfg.show_tray.is_visible(self.replace_taskbar)
                            && let Some(refresher) = &mut self.tray_refresher
                        {
                            refresher.request_refresh(&self.pinned_tray_keys, false);
                        }
                    }
                    self.update_top_bar_window_context(window);
                }
                DockWindowEvent::WindowMoveSizeStart(hwnd_raw) => {
                    self.window_settle.cancel_for(hwnd_raw);
                }
                DockWindowEvent::WindowMoveSizeEnd(hwnd_raw) => {
                    if !self.top_bar.is_empty() {
                        let (bars, monitors) = self.top_bar_settle_geometry();
                        if self.window_settle.on_window_released(
                            hwnd_raw,
                            &bars,
                            &monitors,
                            self.shell_pid,
                        ) {
                            self.wake_bar_animation(window);
                        }
                    }
                    // It may be on another display now.
                    self.track_active_apps();
                    self.update_top_bar_window_context(window);
                }
                DockWindowEvent::WindowShown(hwnd_raw) => {
                    if !self.top_bar.is_empty()
                        && !platform_windows::window_rules::is_placing(hwnd_raw)
                    {
                        let (bars, monitors) = self.top_bar_settle_geometry();
                        if self.window_settle.on_window_appeared(
                            hwnd_raw,
                            &bars,
                            &monitors,
                            self.shell_pid,
                        ) {
                            self.wake_bar_animation(window);
                        }
                    }
                }
                DockWindowEvent::ClockMinuteTick => {
                    if !self.top_bar.is_empty() {
                        let (changed, next_ms) = self.top_bar.update_clock(
                            self.resolved_lang(),
                            self.resolved_24h(),
                            &self.menu_bar_cfg,
                        );
                        window.schedule_clock_timer(next_ms);
                        if changed {
                            self.top_bar.relayout_all(
                                self.resolved_lang(),
                                self.battery,
                                &self.menu_bar_cfg,
                                self.replace_taskbar,
                            );
                            self.top_bar
                                .present_all(&self.theme, self.battery, &self.network);
                        }
                    }
                }
                DockWindowEvent::MenuBarStatusTick => {
                    if !self.top_bar.is_empty() {
                        // Non-blocking background refresh on MTA worker (0.001 ms on UI thread!).
                        if let Some(worker) = &self.status_worker {
                            worker.request_basic_refresh();
                        }
                    }
                }
                DockWindowEvent::SystemStatusReady => {
                    if !self.top_bar.is_empty()
                        && let Some((battery, network)) = self
                            .status_worker
                            .as_ref()
                            .map(SystemStatusWorker::battery_and_network)
                    {
                        let changed = battery != self.battery || network.kind != self.network.kind;
                        self.battery = battery;
                        self.network = network;
                        if changed {
                            self.top_bar.relayout_all(
                                self.resolved_lang(),
                                self.battery,
                                &self.menu_bar_cfg,
                                self.replace_taskbar,
                            );
                            self.top_bar
                                .present_all(&self.theme, self.battery, &self.network);
                        }
                    }
                }
                DockWindowEvent::MenuBarAppBarPosChanged { monitor_idx } => {
                    // Explorer moved the appbars: put this bar's strip back if it drifted.
                    if let Some(bar) = self.top_bar.bars.get_mut(monitor_idx) {
                        bar.reassert_appbar();
                    }
                }
                DockWindowEvent::MenuBarSetActive {
                    monitor_idx,
                    active,
                } => {
                    let mut wake = false;
                    let pinned = &self.top_bar.pinned_tray;
                    if let Some(bar) = self.top_bar.bars.get_mut(monitor_idx) {
                        bar.ui.set_focus_state(active, active, true, &bar.layout);
                        wake = bar.ui.is_animating();
                        bar.present(&self.theme, self.battery, &self.network, pinned);
                    }
                    if wake {
                        self.wake_bar_animation(window);
                    }
                }
                // Control Center's Appearance switch, applied at once while it stays open.
                DockWindowEvent::MenuBarSetTheme { mode } => {
                    self.apply_top_bar_effect(TopBarEffect::SetTheme(mode), window);
                }
                DockWindowEvent::MenuBarTraySync => {
                    let update = self
                        .tray_sync_slot
                        .lock()
                        .ok()
                        .and_then(|mut guard| guard.take());
                    if let Some((next_pins, live_items)) = update {
                        let pins_changed = self.pinned_tray_keys != next_pins;
                        self.pinned_tray_keys = next_pins;
                        if pins_changed {
                            self.save_config();
                        }
                        self.apply_tray_snapshot(&live_items);
                    }
                }
                DockWindowEvent::TrayReady => {
                    if let Some(items) = self
                        .tray_refresher
                        .as_ref()
                        .and_then(|r| r.take_latest(&self.pinned_tray_keys))
                    {
                        self.apply_tray_snapshot(&items);
                    }
                }
                DockWindowEvent::MenuBarMouseMove {
                    monitor_idx,
                    local_x,
                    local_y,
                } => {
                    let mut wake = false;
                    let pinned = &self.top_bar.pinned_tray;
                    if let Some(bar) = self.top_bar.bars.get_mut(monitor_idx) {
                        let hit = bar.layout.hit_test(local_x, local_y);
                        if hit != bar.ui.hovered {
                            bar.ui
                                .set_focus_state(hit, bar.ui.active, true, &bar.layout);
                            wake = bar.ui.is_animating();
                            bar.present(&self.theme, self.battery, &self.network, pinned);
                        }
                    }
                    if wake {
                        self.wake_bar_animation(window);
                    }
                }
                DockWindowEvent::MenuBarMouseLeave { monitor_idx } => {
                    let mut wake = false;
                    let pinned = &self.top_bar.pinned_tray;
                    if let Some(bar) = self.top_bar.bars.get_mut(monitor_idx)
                        && bar.ui.hovered.is_some()
                    {
                        bar.ui.set_focus_state(
                            None,
                            bar.ui.active,
                            bar.ui.monitor_focused,
                            &bar.layout,
                        );
                        wake = bar.ui.is_animating();
                        bar.present(&self.theme, self.battery, &self.network, pinned);
                    }
                    if wake {
                        self.wake_bar_animation(window);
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
                        // With a popup open, the click closes it, as one anywhere else does: on
                        // its own item that is all it does, and on another that one opens in
                        // its place.
                        let popup_open = window.context_menu_open();
                        let its_own = popup_open && bar.ui.active == Some(item_id);
                        if popup_open {
                            window.dismiss_popup(its_own);
                        }
                        if !its_own {
                            self.pending_modal = Some(DeferredTopBarModal::Item {
                                monitor_idx,
                                item_id,
                                secondary_click: false,
                            });
                            window.queue_top_bar_modal();
                        }
                    }
                }
                DockWindowEvent::MenuBarRightClick {
                    monitor_idx,
                    local_x,
                    local_y,
                } => {
                    if let Some(bar) = self.top_bar.bars.get(monitor_idx)
                        && let Some(item_id) = bar.layout.hit_test(local_x, local_y)
                        && matches!(
                            item_id,
                            TopBarItemId::TrayPin(_)
                                | TopBarItemId::Right(
                                    TopBarSystemItem::Tray | TopBarSystemItem::NowPlaying
                                )
                        )
                    {
                        if window.context_menu_open() {
                            window.dismiss_popup(false);
                        }
                        self.pending_modal = Some(DeferredTopBarModal::Item {
                            monitor_idx,
                            item_id,
                            secondary_click: true,
                        });
                        window.queue_top_bar_modal();
                    }
                }
                DockWindowEvent::MenuBarTick { monitor_idx } => {
                    let pinned = &self.top_bar.pinned_tray;
                    if let Some(bar) = self.top_bar.bars.get_mut(monitor_idx) {
                        bar.tick(&self.theme, self.battery, &self.network, pinned);
                    }
                }
                DockWindowEvent::MenuBarLiveFrame { monitor_idx } => {
                    let mut wake = false;
                    let pinned = &self.top_bar.pinned_tray;
                    if let Some(bar) = self.top_bar.bars.get_mut(monitor_idx)
                        && bar.on_live_frame()
                    {
                        wake = bar.ui.is_animating();
                        bar.present(&self.theme, self.battery, &self.network, pinned);
                    }
                    if wake {
                        self.wake_bar_animation(window);
                    }
                }
                DockWindowEvent::LauncherKey => {
                    if launcher_open() {
                        // Tapped again: back into the Dock.
                        close_launcher(true);
                    } else {
                        self.open_launcher(None, window);
                    }
                }
                DockWindowEvent::FinderKey => {
                    if launcher_open() {
                        close_launcher(false);
                    }
                    self.open_finder_from_shortcut(window);
                }
                DockWindowEvent::ActivityKey => {
                    if launcher_open() {
                        close_launcher(false);
                    }
                    spawn_open_activity(ActivityMessage::Focus);
                }
                DockWindowEvent::CalculatorKey => {
                    if launcher_open() {
                        close_launcher(false);
                    }
                    spawn_open_calculator(CalculatorMessage::Focus);
                }
                DockWindowEvent::MissionKey => {
                    if launcher_open() {
                        close_launcher(false);
                    }
                    self.mission_control(MissionRequest::Toggle);
                }
                DockWindowEvent::EmojiKey => {
                    if launcher_open() {
                        close_launcher(false);
                    }
                    // Pressed again, it closes them.
                    let again = emoji_picker_open();
                    if window.context_menu_open() {
                        window.dismiss_popup(again);
                    }
                    if !again {
                        self.pending_modal = Some(DeferredTopBarModal::Emojis);
                        window.queue_top_bar_modal();
                    }
                }
                DockWindowEvent::ClipboardKey => {
                    if launcher_open() {
                        close_launcher(false);
                    }
                    // Pressed again, it closes it.
                    let again = clipboard_panel_open();
                    if window.context_menu_open() {
                        window.dismiss_popup(again);
                    }
                    if !again {
                        self.pending_modal = Some(DeferredTopBarModal::Clipboard);
                        window.queue_top_bar_modal();
                    }
                }
                DockWindowEvent::SpotlightHotkey => {
                    if launcher_open() {
                        close_launcher(false);
                    }
                    self.pending_modal = Some(DeferredTopBarModal::Spotlight);
                    window.queue_top_bar_modal();
                }
                DockWindowEvent::TilingHotkey(action) => {
                    if self.appearance.dock.show_window_tiling {
                        let shell_pid = self.shell_pid;
                        let monitors = all_monitors_metrics();
                        if let DockRole::Main(main) = &mut self.role
                            && let Some(target) = execute_tile_action(
                                action,
                                &monitors,
                                &mut main.tile_history,
                                shell_pid,
                            )
                        {
                            show_tile_preview(target, &self.theme);
                        }
                    }
                }
                DockWindowEvent::IconsReady => {
                    if self.site_apps_seen != site_apps::changes() && self.follow_site_apps() {
                        self.show_row_change(window);
                    }
                    // An app was given another icon (or its own back): read again, the old one
                    // shown until the new one is ready.
                    if self.icons.icons_changed() {
                        self.ensure_all_icons(true);
                    }
                    if self.icons.drain_ready(&self.icon_keys) {
                        // A tile's badge is its app's icon, now the real one.
                        self.refresh_tile_icons();
                        self.render_and_present(window);
                    }
                }
                DockWindowEvent::IpcWake => {
                    if let DockRole::Main(main) = &self.role
                        && let Ok(losses) = main.card_lost.try_recv()
                    {
                        self.start_over(losses, window);
                        return;
                    }
                    // Before anything is drawn: whoever let go of `Alt` waits for the window.
                    let chosen: Vec<SwitcherAction> = match &self.role {
                        DockRole::Main(main) => main.switcher_actions.try_iter().collect(),
                        DockRole::Other(_) => Vec::new(),
                    };
                    for action in chosen {
                        self.handle_switcher_action(action);
                    }
                    // It may be a window on its way into the Dock, or done.
                    self.publish_landings();
                    self.update_visibility(window);
                    // Or a minimized window's picture for its tile, or the window landed in it
                    // (its tile fades in, also when an earlier change already started it).
                    let tiles_changed = self.refresh_tile_icons();
                    if !window.is_hidden() {
                        if self.ui.is_animating() {
                            self.wake_animation(window);
                        }
                        if tiles_changed {
                            self.render_and_present(window);
                        }
                    }
                    let DockRole::Main(main) = &self.role else {
                        self.handle_notes(window);
                        return;
                    };
                    // Only the newest live edit from Settings matters; Finder's other messages
                    // never touch the Dock's Liquid Glass theme.
                    let mut preview = None;
                    let mut set_replace_taskbar = None;
                    let mut set_run_as_admin = None;
                    let mut set_tool_control = None;
                    let control: Vec<ControlRequest> = main.control_rx.try_iter().collect();
                    let mut set_dynamic_wallpaper = None;
                    let mut set_desktop = None;
                    let mut set_lyrics = None;
                    let mut calendar = false;
                    let mut show_clipboard = false;
                    let mut folders = Vec::new();
                    let mission_actions: Vec<MissionAction> =
                        main.mission_actions.try_iter().collect();
                    let strip_actions: Vec<TitleStripAction> =
                        main.strip_actions.try_iter().collect();
                    let media_update = main.media_watch.as_ref().and_then(MediaWatcher::take);
                    while let Ok(message) = main.ipc_rx.try_recv() {
                        match message {
                            FinderMessage::AppearancePreview { appearance } => {
                                preview = Some(appearance);
                            }
                            FinderMessage::SetReplaceTaskbar { enabled } => {
                                set_replace_taskbar = Some(enabled);
                            }
                            FinderMessage::SetRunAsAdmin { enabled } => {
                                set_run_as_admin = Some(enabled);
                            }
                            FinderMessage::SetToolControl { enabled } => {
                                set_tool_control = Some(enabled);
                            }
                            FinderMessage::SetDynamicWallpaper {
                                enabled,
                                light_path,
                                dark_path,
                            } => {
                                set_dynamic_wallpaper = Some((enabled, light_path, dark_path));
                            }
                            FinderMessage::CalendarChanged => calendar = true,
                            FinderMessage::SetDesktop { desktop } => set_desktop = Some(desktop),
                            FinderMessage::SetIslandLyrics { on } => set_lyrics = Some(on),
                            FinderMessage::CustomIconsChanged => {
                                custom_icons::reload();
                                site_apps::reload();
                            }
                            FinderMessage::ShowClipboard => show_clipboard = true,
                            FinderMessage::AddFolder { path } => folders.push(path),
                            FinderMessage::ClearClipboard => {
                                if let Some(clipboard) = &main.clipboard {
                                    clipboard.clear();
                                }
                            }
                            _ => {}
                        }
                    }
                    // The Calendar saved: its alarms and the Menu Bar live pill reload from disk.
                    if calendar {
                        if let Some(alerts) = &main.alerts {
                            alerts.reload();
                        }
                        if let Some(island) = &main.island {
                            island.calendar_changed();
                        }
                        self.top_bar.reload_calendar();
                        if !self.top_bar.is_empty() {
                            let (changed, next_ms) = self.top_bar.update_clock(
                                self.resolved_lang(),
                                self.resolved_24h(),
                                &self.menu_bar_cfg,
                            );
                            window.schedule_clock_timer(next_ms);
                            if changed {
                                self.top_bar.relayout_all(
                                    self.resolved_lang(),
                                    self.battery,
                                    &self.menu_bar_cfg,
                                    self.replace_taskbar,
                                );
                                self.top_bar
                                    .present_all(&self.theme, self.battery, &self.network);
                            }
                        }
                    }
                    if let Some(media) = media_update
                        && media != self.now_playing_media
                    {
                        self.now_playing_media = media;
                        let pill = self
                            .menu_bar_cfg
                            .show_now_playing
                            .then(|| format_now_playing_pill(&self.now_playing_media))
                            .flatten();
                        if self.top_bar.set_now_playing(pill) && !self.top_bar.is_empty() {
                            self.top_bar.relayout_all(
                                self.resolved_lang(),
                                self.battery,
                                &self.menu_bar_cfg,
                                self.replace_taskbar,
                            );
                            self.top_bar
                                .present_all(&self.theme, self.battery, &self.network);
                        }
                    }
                    if let Some(mut appearance) = preview {
                        appearance.glass = appearance.glass.sanitize();
                        self.apply_appearance(appearance, window);
                    }
                    // View options chosen in the desktop's own menus. Whether it is on at all
                    // is for Settings to say.
                    if let Some(desktop) = set_desktop {
                        let mut appearance = self.appearance;
                        let enabled = appearance.desktop.enabled;
                        appearance.desktop = desktop.sanitize();
                        appearance.desktop.enabled = enabled;
                        self.apply_appearance(appearance, window);
                        spawn_notify_settings(appearance);
                    }
                    // The Finder looked whether it is a folder.
                    let stacks = folders.iter().filter_map(|path| PinnedStack::from_folder_path(path));
                    let added = stacks.map(|stack| self.model.pin_stack(stack)).filter(|&added| added).count();
                    if added > 0 {
                        self.stacks_changed(window);
                    }
                    if show_clipboard && !clipboard_panel_open() {
                        self.apply_top_bar_effect(TopBarEffect::Clipboard, window);
                    }
                    if let Some(on) = set_lyrics {
                        let mut appearance = self.appearance;
                        appearance.island.lyrics = on;
                        self.apply_appearance(appearance, window);
                        spawn_notify_settings(appearance);
                    }
                    if let Some(enabled) = set_replace_taskbar
                        && enabled != self.replace_taskbar
                    {
                        self.toggle_replace_taskbar(window);
                    }
                    if let Some(enabled) = set_run_as_admin {
                        self.set_run_as_admin(enabled, window);
                    }
                    // Before the switch itself: whoever asked is still waiting to be told.
                    for request in control {
                        self.handle_control(&request, window);
                    }
                    if let Some(enabled) = set_tool_control {
                        self.set_tool_control(enabled, window);
                    }
                    if let Some((enabled, light_path, dark_path)) = set_dynamic_wallpaper {
                        let now_dark = self.appearance.interface.dark(self.os_dark);
                        if let DockRole::Main(main) = &mut self.role {
                            main.dynamic_wallpaper = enabled;
                            main.light_wallpaper = light_path;
                            main.dark_wallpaper = dark_path;
                            if enabled {
                                let chosen = if now_dark {
                                    main.dark_wallpaper.clone()
                                } else {
                                    main.light_wallpaper.clone()
                                };
                                if let Some(path) = chosen.filter(|p| !p.trim().is_empty()) {
                                    let _ = std::thread::Builder::new()
                                        .name("mako-dynamic-wallpaper".into())
                                        .spawn(move || {
                                            let _ = apply_desktop_wallpaper(
                                                std::path::Path::new(&path),
                                            );
                                        });
                                }
                            }
                        }
                        self.save_config();
                    }
                    for action in mission_actions {
                        self.handle_mission_action(action, window);
                    }
                    for action in strip_actions {
                        self.handle_strip_action(action);
                    }
                    self.handle_requests(window);
                }
                DockWindowEvent::DisplayOrWallpaperChanged => {
                    window.refresh_live_capture();
                    let next_mon = self.read_monitor();
                    let screen_or_dpi_changed = next_mon.screen_rect != self.monitor.screen_rect
                        || (next_mon.dpi_scale - self.monitor.dpi_scale).abs() > 1e-3;
                    let work_area_changed = next_mon.work_area != self.monitor.work_area;
                    self.set_monitor(next_mon);
                    // On any display, for the main Dock: there is a menu bar on each.
                    let displays_changed =
                        self.is_main() && displays_changed(&self.monitors, &all_monitors_metrics());
                    if screen_or_dpi_changed || displays_changed {
                        // A monitor added or a scale change brings Explorer's taskbars back.
                        if let DockRole::Main(main) = &mut self.role {
                            main.taskbar.reapply();
                        }
                        self.apply_appbar_if_enabled();
                        self.rebuild_top_bars(window);
                    }
                    self.refresh_wallpapers();
                    if screen_or_dpi_changed || work_area_changed {
                        self.refresh_geometry_and_buffers();
                        self.render_and_present(window);
                    }
                    // Displays came or went: a Dock for each, and the apps on each.
                    self.reconcile_other_docks(window);
                    if filters_by_display(
                        self.appearance.dock.displays,
                        self.appearance.dock.apps_scope,
                    ) && self.refresh_windows()
                    {
                        self.show_row_change(window);
                    }
                    self.look_for_cover();
                    self.update_visibility(window);
                }
                DockWindowEvent::AppBar(AppBarNotice::PosChanged) => {
                    // Another appbar or the taskbar moved: ask for the strip again (a no-op
                    // when Windows grants the same one, so two bars never bounce).
                    let anchor = self.anchor();
                    self.apply_appbar_if_enabled();
                    if self.anchor() != anchor {
                        self.refresh_geometry_and_buffers();
                        self.render_and_present(window);
                    }
                }
                DockWindowEvent::AppBar(AppBarNotice::FullScreen(_)) => {
                    self.look_for_cover();
                    self.update_visibility(window);
                    self.update_top_bar_window_context(window);
                }
                DockWindowEvent::WindowsMoved => {
                    // The app that came forward may have landed above the Dock itself.
                    self.keep_on_top(window);
                    self.recheck_newly_shown_under_top_bar(window);
                    self.look_for_cover();
                    self.update_visibility(window);
                    self.update_top_bar_window_context(window);
                    // A window moved to another display: it leaves this Dock for that one.
                    if filters_by_display(
                        self.appearance.dock.displays,
                        self.appearance.dock.apps_scope,
                    ) && self.refresh_windows()
                    {
                        self.show_row_change(window);
                    }
                }
                DockWindowEvent::EdgeHover(on) => {
                    self.at_edge = on;
                    if on && self.slide.is_hidden() {
                        self.reveal_trace = Some(Instant::now());
                        diag_log(&format!(
                            "dock reveal: the pointer reached the edge at {:?} (delay {} ms)",
                            self.monitor.screen_rect, self.appearance.dock.reveal_delay_ms
                        ));
                    } else if !on
                        && self.slide.is_hidden()
                        && let Some(at) = self.reveal_trace.take()
                    {
                        diag_log(&format!(
                            "dock reveal: the pointer left the edge after {} ms, Dock not shown",
                            at.elapsed().as_millis()
                        ));
                    }
                    self.update_visibility(window);
                }
                DockWindowEvent::VisibilityWake => {
                    self.visibility_wake = None;
                    self.update_visibility(window);
                }
                DockWindowEvent::WindowAttention(win_id) => {
                    if let Some(idx) = self.model.mark_window_attention(win_id) {
                        if self.appearance.dock.animate_launch {
                            self.ui.start_attention_bounce(idx);
                            self.wake_animation(window);
                        }
                        self.render_and_present(window);
                    }
                }
                DockWindowEvent::AppBar(_) => {}
                DockWindowEvent::ExplorerRestarted => {
                    // Explorer shows its taskbar again and has forgotten every appbar. Also
                    // sent when the primary monitor's scale changes: all of this is idempotent.
                    diag_log("Explorer's taskbar (re)started: hiding it and reserving again");
                    if let DockRole::Main(main) = &mut self.role {
                        main.taskbar.reapply();
                    }
                    for bar in &mut self.top_bar.bars {
                        bar.renew_appbar();
                    }
                    self.appbar.forget_registration();
                    self.set_monitor(self.read_monitor());
                    self.apply_appbar_if_enabled();
                    self.refresh_geometry_and_buffers();
                    self.render_and_present(window);
                    self.update_visibility(window);
                }
                DockWindowEvent::SystemThemeChanged => {
                    // It comes with a new wallpaper or desktop colour too.
                    self.refresh_wallpapers();
                    let dark = windows_apps_use_dark_theme();
                    if dark != self.os_dark {
                        self.os_dark = dark;
                        self.apply_appearance(self.appearance, window);
                    }
                }
                DockWindowEvent::CloseRequested if !self.is_main() => {
                    // Only this display's Dock closes; the main Dock forgets it.
                    if let DockRole::Other(link) = &self.role {
                        link.ask(DockRequest::Gone(link.device.clone()));
                    }
                    window.set_hidden(true);
                    window.request_quit();
                }
                DockWindowEvent::EmergencyExitHotkey | DockWindowEvent::CloseRequested => {
                    self.shutdown_before_exit(window);
                }
            }
        }
    }

    impl DockWindowHandler for DockApp {
        fn hit_test_interactive(&self, local_x: f32, local_y: f32) -> bool {
            !matches!(self.hit_at(local_x, local_y), HitResult::None)
        }

        fn activates_on_press(&self, local_x: f32, local_y: f32) -> bool {
            let over_launcher = launcher_open();
            self.pressing_over_launcher.set(over_launcher);
            match self.hit_at(local_x, local_y) {
                HitResult::Utility(_) => true,
                HitResult::Item(idx) => {
                    let Some(item) = self.model.items().get(idx) else {
                        return false;
                    };
                    // The launcher takes the keyboard itself, and gives it back to the app.
                    if item.is_launcher() {
                        return false;
                    }
                    // A click on the app that is already active minimizes it: the Dock must not take
                    // the foreground first. Every other icon launches or focuses an app.
                    !item
                        .primary_window()
                        .is_some_and(|window| {
                            !over_launcher && !Self::is_finder(item) && is_active_window(window)
                        })
                }
                _ => false,
            }
        }

        fn can_drag_target(&self, local_x: f32, local_y: f32) -> bool {
            match self.hit_at(local_x, local_y) {
                HitResult::Item(_) => true,
                HitResult::Utility(u) => matches!(
                    self.model.utilities().get(u).map(|it| &it.kind),
                    Some(DockUtilityKind::Stack(_))
                ),
                _ => false,
            }
        }

        fn accepts_external_drop(
            &self,
            local_x: f32,
            local_y: f32,
            has_files: bool,
            has_dirs: bool,
        ) -> bool {
            if !has_files {
                return false;
            }
            match self.hit_at(local_x, local_y) {
                HitResult::Utility(u) => self.model.utilities().get(u).is_some(),
                HitResult::Item(idx) => self
                    .model
                    .items()
                    .get(idx)
                    .is_some_and(|it| !it.exec.trim().is_empty()),
                HitResult::PillBackground => has_dirs,
                _ => false,
            }
        }

        fn click_target(&self, local_x: f32, local_y: f32) -> Option<u64> {
            let hit = self.hit_at(local_x, local_y);
            if let Some(at) = self.reveal_trace {
                // Asked on press and on release: while the Dock comes back, the log shows
                // every button that reached it.
                diag_log(&format!(
                    "dock reveal: button at ({local_x:.0}, {local_y:.0}) on {hit:?}, {} ms after \
                     the pointer reached the edge, {:.1} px from rest",
                    at.elapsed().as_millis(),
                    self.slide_px
                ));
            }
            match hit {
                HitResult::Item(idx) => {
                    Some(self.icon_key_hashes.get(idx).copied().unwrap_or(idx as u64))
                }
                HitResult::Utility(u) => Some(
                    0x8000_0000_0000_0000
                        | self
                            .model
                            .utilities()
                            .get(u)
                            .map_or(u as u64, |it| hash_icon_key(&it.id)),
                ),
                _ => None,
            }
        }

        fn on_event(&mut self, window: &mut LayeredDockWindow, event: DockWindowEvent) {
            // While it moves, the frame log keeps what else the thread was busy with.
            if !self.is_animating || matches!(event, DockWindowEvent::AnimationTick) {
                self.handle_event(window, event);
            } else {
                let name = format!("{event:?}");
                let name = name.split([' ', '(', '{']).next().unwrap_or_default();
                let began = Instant::now();
                self.handle_event(window, event);
                self.anim_telemetry.event(name, began.elapsed());
            }
            self.sync_name(window);
            self.say_state();
        }

        fn take_top_bar_modal(&mut self, window: &mut LayeredDockWindow) -> Option<TopBarModalJob> {
            let modal = self.pending_modal.take()?;
            let dcomp_ctx = window.dcomp_ctx().cloned();
            let lang = self.resolved_lang();
            let use_24h = self.resolved_24h();
            let worker = self.status_worker.as_ref()?;

            match modal {
                DeferredTopBarModal::Spotlight => {
                    // Where the pointer is, as that is where one is looking.
                    let monitor = pointer_monitor(&self.monitors)
                        .or_else(|| self.monitors.first().copied())
                        .unwrap_or(MonitorEntry {
                            metrics: self.monitor,
                            is_primary: true,
                            hmon_raw: 0,
                        });
                    let spotlight_catalog = self.merged_spotlight_catalog(worker, lang);
                    worker.request_spotlight_refresh(self.model.pinned().to_vec(), lang);
                    Some(TopBarModalJob::Spotlight {
                        monitor,
                        theme: Box::new(self.theme.clone()),
                        lang,
                        use_24h,
                        quick_actions: self.menu_bar_cfg.spotlight_quick_actions,
                        spotlight_catalog,
                        dcomp_ctx,
                        capture_source: self.capture_for(&monitor, window),
                    })
                }
                DeferredTopBarModal::Clipboard => {
                    let clips = match &self.role {
                        DockRole::Main(main) => main.clipboard.as_ref()?.clips(),
                        DockRole::Other(link) => link.clips.clone()?,
                    };
                    let aim = clip_aim();
                    let monitor = aim
                        .place()
                        .and_then(|(x, y)| monitor_at(&self.monitors, x, y))
                        .or_else(|| self.monitors.first().copied())
                        .unwrap_or(MonitorEntry { metrics: self.monitor, is_primary: true, hmon_raw: 0 });
                    Some(TopBarModalJob::Clipboard {
                        aim,
                        monitor,
                        theme: Box::new(self.theme.clone()),
                        lang,
                        use_24h,
                        clips,
                        animated: self.appearance.animations.enabled
                            && !self.appearance.reduce_motion,
                        dcomp_ctx,
                        capture_source: self.capture_for(&monitor, window),
                    })
                }
                DeferredTopBarModal::Emojis => {
                    let aim = emoji_aim();
                    let monitor = pointer_monitor(&self.monitors)
                        .or_else(|| self.monitors.first().copied())
                        .unwrap_or(MonitorEntry { metrics: self.monitor, is_primary: true, hmon_raw: 0 });
                    Some(TopBarModalJob::Emojis {
                        aim,
                        monitor,
                        theme: Box::new(self.theme.clone()),
                        lang,
                        wants_pack: self.appearance.defaults.emoji_noto,
                        animated: self.appearance.animations.enabled
                            && !self.appearance.reduce_motion,
                        dcomp_ctx,
                        capture_source: self.capture_for(&monitor, window),
                    })
                }
                DeferredTopBarModal::Launcher(display) => {
                    let monitor = self.launcher_monitor(display);
                    let catalog = self.merged_spotlight_catalog(worker, lang);
                    // What was opened since then shows up as soon as it is read.
                    let updates = CatalogUpdates::default();
                    let pinned = self.model.pinned().to_vec();
                    worker.refresh_spotlight_into(pinned, lang, &updates);
                    Some(TopBarModalJob::Launcher {
                        monitor,
                        theme: Box::new(self.theme.clone()),
                        lang,
                        use_24h,
                        quick_actions: self.menu_bar_cfg.spotlight_quick_actions,
                        preferences: self.appearance.launcher,
                        keeps_clips: self.menu_bar_cfg.spotlight_clipboard_history,
                        catalog,
                        updates,
                        control_center: Box::new(worker.control_center()),
                        animated: self.appearance.animations.enabled
                            && !self.appearance.reduce_motion,
                        notify_hwnd_raw: window.hwnd().0 as isize,
                        dcomp_ctx,
                        capture_source: self.capture_for(&monitor, window),
                    })
                }
                DeferredTopBarModal::Welcome => {
                    let monitor = self
                        .monitors
                        .iter()
                        .copied()
                        .find(|m| m.is_primary)
                        .or_else(|| self.monitors.first().copied())
                        .unwrap_or(MonitorEntry {
                            metrics: self.monitor,
                            is_primary: true,
                            hmon_raw: 0,
                        });
                    Some(TopBarModalJob::Welcome {
                        monitor,
                        theme: Box::new(self.theme.clone()),
                        lang,
                        spotlight_hotkey: self
                            .menu_bar_cfg
                            .spotlight_hotkey
                            .label(shell_core::i18n::settings_strings(lang))
                            .to_string(),
                        dcomp_ctx,
                        capture_source: self.capture_for(&monitor, window),
                    })
                }
                DeferredTopBarModal::AllowTools => {
                    // Where the pointer is: the switch was just turned on there.
                    let monitor = pointer_monitor(&self.monitors)
                        .or_else(|| self.monitors.first().copied())
                        .unwrap_or(MonitorEntry {
                            metrics: self.monitor,
                            is_primary: true,
                            hmon_raw: 0,
                        });
                    Some(TopBarModalJob::AllowTools {
                        monitor,
                        theme: Box::new(self.theme.clone()),
                        lang,
                        dcomp_ctx,
                        capture_source: self.capture_for(&monitor, window),
                    })
                }
                DeferredTopBarModal::Item {
                    monitor_idx,
                    item_id,
                    secondary_click,
                } => {
                    let (monitor, scrub_targets, active_app) = self
                        .top_bar
                        .bars
                        .get(monitor_idx)
                        .map(|b| (b.monitor, b.scrub_targets(), b.active_app.clone()))?;
                    // Kick only the targeted background refresh relevant to the clicked item.
                    let scope = refresh_scope_for_item(item_id);
                    if scope.network_scan {
                        worker.request_network_scan();
                    }
                    if scope.control_center {
                        worker.request_control_center_refresh(monitor.hmon_raw, lang);
                    }
                    if scope.spotlight {
                        worker.request_spotlight_refresh(self.model.pinned().to_vec(), lang);
                    }
                    let (battery, network) = worker.battery_and_network();
                    let control_center = scope.control_center.then(|| worker.control_center());
                    let spotlight_catalog = self.merged_spotlight_catalog(worker, lang);
                    Some(TopBarModalJob::BarItem(Box::new(BarItemJob {
                        monitor_idx,
                        initial_item: item_id,
                        secondary_click,
                        notify_hwnd_raw: window.hwnd().0 as isize,
                        monitor,
                        theme: self.theme.clone(),
                        lang,
                        use_24h,
                        gpu_active: window.has_gpu_glass(),
                        active_app,
                        all_windows: self.windows.as_ref().clone(),
                        shell_pid: self.shell_pid,
                        pinned_apps: self.model.pinned().to_vec(),
                        menu_bar_cfg: self.menu_bar_cfg,
                        battery,
                        network,
                        control_center,
                        now_playing_media: self.now_playing_media.clone(),
                        spotlight_catalog,
                        pinned_tray_keys: self.pinned_tray_keys.clone(),
                        pinned_tray_items: self.top_bar.pinned_tray.clone(),
                        tray_sync_slot: Arc::clone(&self.tray_sync_slot),
                        scrub_targets,
                        dcomp_ctx,
                        capture_source: self.capture_for(&monitor, window),
                    })))
                }
            }
        }

        fn finish_top_bar_modal(&mut self, window: &mut LayeredDockWindow, effect: TopBarEffect) {
            self.apply_top_bar_effect(effect, window);
            if let Some(worker) = &self.status_worker {
                worker.request_basic_refresh();
            }
            if self.top_bar.any_animating() {
                self.wake_bar_animation(window);
            }
        }
    }

    impl DockApp {
        /// Opens the launcher on `display`, or where the pointer is, in place of the popup open.
        fn open_launcher(&mut self, display: Option<ScreenRect>, window: &mut LayeredDockWindow) {
            if window.context_menu_open() {
                window.dismiss_popup(false);
            }
            self.pending_modal = Some(DeferredTopBarModal::Launcher(display));
            window.queue_top_bar_modal();
        }

        /// The display the launcher opens on: the one asked for or the pointer's, when a Dock
        /// is there for it to come out of, or else the main Dock's.
        fn launcher_monitor(&self, display: Option<ScreenRect>) -> MonitorEntry {
            let on = |rect: ScreenRect| {
                let mut all = self.monitors.iter().copied();
                all.find(|m| m.metrics.screen_rect == rect)
            };
            display
                .map_or_else(|| pointer_monitor(&self.monitors), on)
                .filter(|m| dock_glass_on(m.metrics.screen_rect).is_some())
                .or_else(|| on(self.monitor.screen_rect))
                .unwrap_or(MonitorEntry {
                    metrics: self.monitor,
                    is_primary: true,
                    hmon_raw: 0,
                })
        }

        fn merged_spotlight_catalog(
            &self,
            worker: &SystemStatusWorker,
            lang: Language,
        ) -> Arc<[SpotlightItem]> {
            let base = worker.spotlight_catalog();
            let open_windows = if self.menu_bar_cfg.spotlight_open_windows {
                build_open_window_spotlight_items(self.windows.as_ref(), self.shell_pid, lang)
            } else {
                Vec::new()
            };
            let clipboard_items = if self.menu_bar_cfg.spotlight_clipboard_history
                && let DockRole::Main(main) = &self.role
                && let Some(clipboard) = &main.clipboard
            {
                clipboard.snapshot_spotlight_items(lang)
            } else {
                Vec::new()
            };
            if open_windows.is_empty() && clipboard_items.is_empty() {
                return base;
            }
            let mut merged =
                Vec::with_capacity(open_windows.len() + clipboard_items.len() + base.len());
            merged.extend(open_windows);
            merged.extend(clipboard_items);
            merged.extend(base.iter().cloned());
            Arc::from(merged)
        }
    }

    /// This Mako is to be followed by another one once it has put everything back.
    static START_ANEW: AtomicBool = AtomicBool::new(false);
    /// That one is not to ask for an administrator's rights, this once.
    static ANEW_WITHOUT_ADMIN: AtomicBool = AtomicBool::new(false);
    /// How many in a row lost the graphics card, up to this one.
    static ANEW_LOSSES: AtomicUsize = AtomicUsize::new(0);

    /// What the Mako that follows one started with `args` starts with.
    fn anew_args(
        args: impl Iterator<Item = String>,
        without_admin: bool,
        losses: usize,
    ) -> Vec<String> {
        // Those were for the one before.
        let kept = args.filter(|arg| arg != WITHOUT_ADMIN && arg != CARD_LOST);
        kept.chain(without_admin.then(|| WITHOUT_ADMIN.to_string()))
            .chain(std::iter::repeat_n(CARD_LOST.to_string(), losses))
            .collect()
    }

    /// How many Makos in a row lost the graphics card, with this one, started with `args`, that had
    /// it for `lasted`. `None`: another one would only lose it too.
    fn losses_in_a_row(args: impl Iterator<Item = String>, lasted: Duration) -> Option<usize> {
        let before = if lasted < LOST_SOON { args.filter(|arg| arg == CARD_LOST).count() } else { 0 };
        (before < MOST_LOSSES).then_some(before + 1)
    }

    pub fn run() -> anyhow::Result<()> {
        // Started by the Mako that runs, to take what is dragged to its island: not a shell.
        let mut args = std::env::args().skip(1);
        if args.next().as_deref() == Some(CARRIES_FOR_ISLAND) {
            carry_for_island(&args.next().unwrap_or_default());
            return Ok(());
        }
        program_began();
        run_shell()?;
        if START_ANEW.load(Ordering::Acquire) {
            let without_admin = ANEW_WITHOUT_ADMIN.load(Ordering::Acquire);
            let losses = ANEW_LOSSES.load(Ordering::Acquire);
            start_as_user(&anew_args(std::env::args().skip(1), without_admin, losses));
        }
        Ok(())
    }

    /// `None` when Mako runs already.
    fn only_instance() -> anyhow::Result<Option<SingleInstanceGuard>> {
        match SingleInstanceGuard::acquire() {
            Ok(guard) => Ok(Some(guard)),
            Err(PortError::AlreadyRunning) => Ok(None),
            Err(e) => Err(e).context("failed to acquire single-instance mutex"),
        }
    }

    fn run_shell() -> anyhow::Result<()> {
        // 1. Per-Monitor v2 DPI awareness before any Win32 window or monitor queries.
        enable_per_monitor_v2();

        let cli = CliOptions::parse();
        if cli.probe_dwm_visual {
            return run_probe_dwm_visual().map_err(anyhow::Error::msg);
        }

        // 2. Single-instance mutex (clean exit if already running).
        let Some(mut single_instance) = only_instance()? else {
            return Ok(());
        };

        let config_path = cli.config_path.unwrap_or_else(default_config_path);
        share_dock_config_path(&config_path);
        let config_existed = config_path.exists();
        let mut config = DockConfig::load_or_create(&config_path)
            .with_context(|| format!("failed to load dock config at {}", config_path.display()))?;
        if config.run_as_admin
            && !cli.without_admin
            && can_elevate()
            && cli.smoke_test_ms.is_none()
        {
            // The one that takes over finds nobody here.
            drop(single_instance);
            if start_elevated(&std::env::args().skip(1).collect::<Vec<_>>()) {
                return Ok(());
            }
            // Not allowed to: then as any app, until the next start.
            let Some(guard) = only_instance()? else {
                return Ok(());
            };
            single_instance = guard;
        }
        let _single_instance = single_instance;
        stay_within_reach();
        if !config_existed
            && config.stacks.is_empty()
            && let Some(downloads) = default_downloads_folder()
            && let Some(stack) = PinnedStack::from_folder_path(&downloads.to_string_lossy())
        {
            config.stacks.push(stack);
            let _ = config.save(&config_path);
        }

        let os_dark = windows_apps_use_dark_theme();
        let mut appearance = config.appearance();
        if let Some(mode) = cli.theme_override {
            appearance.glass.style = GlassMode::fixed(mode);
        }
        platform_windows::app_icons::show(appearance.dock.app_icons);
        let theme_mode = appearance.glass_mode(os_dark);
        let theme = DockTheme::from_mode(theme_mode)
            .with_overrides(config.icon_size, config.max_magnification)
            .with_appearance(appearance, os_dark);
        let reserve_appbar = cli.reserve_appbar || config.reserve_appbar;
        let replace_taskbar = cli
            .replace_taskbar_override
            .unwrap_or(config.replace_taskbar);

        let menu_bar_cfg = config.menu_bar.beside(&config.island);
        let system_lang = system_ui_language();
        let system_24h = system_prefers_24h_clock();

        let monitors = all_monitors_metrics();
        let mut monitor = primary_monitor_metrics();
        let shell_pid = std::process::id();
        let tracker = Win32WindowTracker;
        let mut model = DockModel::from_config(&config);
        model.set_trash_label(ui_strings(menu_bar_cfg.language.resolve(system_lang)).dock_trash);
        let initial_windows = tracker.list_windows().unwrap_or_default();
        model.sync_windows(&initial_windows, shell_pid);
        let windows = Arc::new(initial_windows.clone());
        let battery = query_battery_status_fast(PowerMode::Balanced);
        let network = NetworkStatus::default();

        // Hide Windows taskbar(s), reserve top menu bar work area across enabled monitors, and
        // spawn 0%-CPU `shell-recovery.exe --watch-pid` failsafe (restored on exit/logoff/crash!).
        let mut taskbar = TaskbarReplacementGuard::new();
        // macOS-style desktop: no Windows drop shadow under app windows while the shell runs
        // (session-only; restored on exit, and by the recovery watchdog after a crash).
        let window_shadows = WindowShadowGuard::suppress();
        if replace_taskbar {
            taskbar.activate();
            monitor = primary_monitor_metrics();
        } else {
            restore_leftover_taskbar_state();
        }

        // Sized for the largest Dock Settings offers (see `DockApp::canvas_theme`).
        let dock_pos = appearance.dock.position;
        let (cw, ch) = dock_canvas(
            model.items().len(),
            model.utilities().len(),
            &theme,
            monitor,
            dock_pos,
        );
        let initial_rect = DockApp::compute_window_rect(
            dock_anchor_for(monitor, replace_taskbar, None, dock_pos),
            cw,
            ch,
            dock_pos,
        );

        // 3. Create the shader presenter and the separate native input window.
        let mut window =
            LayeredDockWindow::create(initial_rect).context("failed to create Dock window")?;
        if let Some(error) = window.gpu_glass_error() {
            diag_log(&format!("Dock glass fallback: {error}"));
        }

        let (card_tx, card_lost) = mpsc::channel();
        if cli.smoke_test_ms.is_none() {
            let wake = window.ipc_wake_handle();
            window.when_graphics_are_lost(move |lasted| {
                let _ = card_tx.send(losses_in_a_row(std::env::args().skip(1), lasted));
                wake.wake();
            });
        }

        // 4. Register emergency exit hotkey (`Ctrl+Alt+Shift+F11`), Spotlight (`Alt+Space`), and off-thread window sync.
        let _hotkey = EmergencyHotkeyGuard::register(window.hwnd()).ok();
        let spotlight_hotkey = if menu_bar_cfg.search_hotkey_enabled {
            SpotlightHotkeyGuard::register(window.hwnd()).ok()
        } else {
            None
        };
        let glass_captures = GlassCaptures::default();
        glass_captures.set(window.capture_source().into_iter().collect());
        let window_sync = AsyncWindowTracker::start(
            window.hwnd(),
            glass_captures.clone(),
            taskbar.enforce_handle(),
            initial_windows.clone(),
        )
        .ok();
        let win_hooks = window_sync
            .as_ref()
            .map(|sync| WinEventHookGuard::install_for_tracker(sync, window.hwnd()));

        // 5. Optional appbar reservation of the Dock's strip (maximized windows stop above the
        //    Dock). Works with the taskbar replaced too: Mako no longer writes the work area,
        //    so Windows keeps this reservation itself.
        let mut appbar = Win32AppBarHost::on_edge(window.hwnd(), AppBarEdge::from(dock_pos));
        if appearance.dock.hide_mode.reserves() {
            let _ = appbar.reserve(DockApp::reserved_height(&theme), monitor.screen_rect);
            monitor = primary_monitor_metrics();
        }

        let rect = DockApp::compute_window_rect(
            dock_anchor_for(monitor, replace_taskbar, appbar.reserved(), dock_pos),
            cw,
            ch,
            dock_pos,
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

        let icon_targets = DockIconTargets::new();
        icon_targets.watch(window.ipc_wake_handle());
        // The Dock's glass sees the animations through these.
        icon_targets.set_glass_captures(glass_captures.clone());
        let mut window_animator = WindowAnimator::new(icon_targets.clone());
        let next_forward = window_animator.next_forward();
        window_animator.apply_settings(appearance.animations);
        platform_windows::window_rules::apply_preferences(appearance.windows);

        let (request_tx, requests) = mpsc::channel();
        let (control_tx, control_rx) = mpsc::channel();
        let (switcher_tx, switcher_actions) = mpsc::channel();
        let (mission_tx, mission_actions) = mpsc::channel();
        let (strip_tx, strip_actions) = mpsc::channel();
        let trash_monitor = Some(AsyncTrashMonitor::start(window.hwnd()));
        let main = MainServices {
            window_animator,
            alerts: AlertService::start(
                AlertLook {
                    appearance,
                    theme: theme.clone(),
                },
                // The banners are carved from the Dock's glass.
                window.capture_source(),
            ),
            hud: SystemHudService::start(
                AlertLook {
                    appearance,
                    theme: theme.clone(),
                },
                window.capture_source(),
                appearance.dock.show_system_hud,
                appearance.dock.show_media_hud,
            ),
            island: None,
            switcher: WindowSwitcherService::start(
                AlertLook {
                    appearance,
                    theme: theme.clone(),
                },
                window.capture_source(),
                shell_pid,
                Arc::clone(&windows),
                appearance.dock.show_window_switcher,
                switcher_tx,
                window.ipc_wake_handle(),
                next_forward,
            ),
            switcher_actions,
            mission_control: cli
                .smoke_test_ms
                .is_none()
                .then(|| {
                    MissionControlService::start(
                        AlertLook {
                            appearance,
                            theme: theme.clone(),
                        },
                        shell_pid,
                        Arc::clone(&windows),
                        glass_captures.clone(),
                        mission_tx,
                        window.ipc_wake_handle(),
                    )
                })
                .flatten(),
            mission_actions,
            title_strips: cli
                .smoke_test_ms
                .is_none()
                .then(|| {
                    TitleStripService::start(
                        appearance.window_buttons,
                        strip_look(appearance, os_dark),
                        strip_tx.clone(),
                        window.ipc_wake_handle(),
                    )
                })
                .flatten(),
            strip_actions,
            strip_tx,
            tiling_hotkeys: appearance
                .dock
                .show_window_tiling
                .then(|| TilingHotkeysGuard::register(window.hwnd())),
            system_shortcuts: cli
                .smoke_test_ms
                .is_none()
                .then(|| SystemShortcuts::start(window.hwnd(), shortcut_config(&appearance)))
                .flatten(),
            tile_history: TileHistory::default(),
            trash_monitor,
            clipboard: ClipboardHistoryService::start(
                menu_bar_cfg.spotlight_clipboard_history,
                appearance.clipboard,
            ),
            media_watch: (menu_bar_cfg.enabled && menu_bar_cfg.show_now_playing).then(|| {
                let watch = MediaWatcher::start(MediaPlaybackState::default());
                let wake = window.ipc_wake_handle();
                watch.on_change(move || wake.wake());
                watch
            }),
            dynamic_wallpaper: config.dynamic_wallpaper,
            light_wallpaper: config.light_wallpaper.clone(),
            dark_wallpaper: config.dark_wallpaper.clone(),
            onboarding_completed: config.onboarding_completed,
            win_hooks,
            window_sync,
            others: Vec::new(),
            glass_captures,
            taskbar,
            menu_styler,
            ipc_rx,
            tool_control: config.tool_control,
            control: None,
            control_rx,
            card_lost,
            control_tx,
            requests,
            request_tx,
            wake: window.ipc_wake_handle(),
            sentinel: SentinelGuard::spawn(),
            smoke_test_ms: cli.smoke_test_ms,
            run_as_admin: config.run_as_admin,
            window_shadows: Some(window_shadows),
            desktop: cli
                .smoke_test_ms
                .is_none()
                .then(|| DesktopService::start(config_path.clone(), appearance)),
        };
        if cli.smoke_test_ms.is_none() {
            platform_windows::file_dialogs::follow(appearance.defaults.finder_in_every_app);
        }
        if cli.smoke_test_ms.is_none() && appearance.defaults.emoji_win_dot {
            prepare_emoji_picker(appearance.defaults.emoji_noto);
        }
        let mut app = DockApp::new(
            &window,
            DockParts {
                shell_pid,
                config_path,
                reserve_appbar,
                replace_taskbar,
                theme,
                appearance,
                os_dark,
                monitor,
                rect,
                model,
                windows,
                icon_targets,
                appbar,
            },
            DockRole::Main(Box::new(main)),
        );
        // `Show apps from: This Display` keeps the ones on this display.
        app.refresh_windows();
        app.sync_island(&window);
        app.menu_bar_cfg = menu_bar_cfg;
        app.system_lang = system_lang;
        app.system_24h = system_24h;
        app.monitors = monitors;
        app.battery = battery;
        app.network = network;
        app.status_worker = Some(status_worker);
        app.pinned_tray_keys = config.pinned_tray_items.clone();
        app.spotlight_hotkey = spotlight_hotkey;

        // Which sites' apps there are, before their names and icons are asked for.
        site_apps::start();
        app.follow_site_apps();
        // Pre-populate startup icons synchronously so Frame #0 renders crisp icons with zero pop-in.
        app.ensure_all_icons(false);
        app.rebuild_top_bars(&mut window);
        // Start the `Shell_TrayWnd` proxy AFTER `ABE_TOP` AppBars are registered with Explorer.
        app.tray_refresher = Some(AsyncTrayRefresher::start(window.hwnd()));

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
        app.sync_icon_targets(&window);
        app.look_for_cover();
        app.update_visibility(&mut window);
        // `Show Dock on: All Displays`: a Dock on each of the other displays.
        app.reconcile_other_docks(&window);
        if (!config.onboarding_completed || cli.show_welcome) && cli.smoke_test_ms.is_none() {
            app.pending_modal = Some(DeferredTopBarModal::Welcome);
            window.queue_top_bar_modal();
        }
        match consent::leave_now(config.tool_control) {
            Leave::Given => {
                if let DockRole::Main(main) = &mut app.role {
                    main.let_tools_in();
                }
            }
            // Turned on while Mako was not an administrator, or by a program: asked again at the
            // next start when there is something else to ask now.
            Leave::Ask if app.pending_modal.is_none() && cli.smoke_test_ms.is_none() => {
                app.pending_modal = Some(DeferredTopBarModal::AllowTools);
                window.queue_top_bar_modal();
            }
            Leave::Ask => {}
            // Turned off while Mako was not an administrator, and could not take the user's yes
            // back: it does not count for the next time a program turns it on.
            Leave::Off if cli.smoke_test_ms.is_none() => {
                consent::keep(false);
            }
            Leave::Off => {}
        }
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

    /// What a Dock on another display starts from.
    struct OtherSeed {
        link: MainLink,
        appearance: Appearance,
        os_dark: bool,
        replace_taskbar: bool,
        reserve_appbar: bool,
        model: DockModel,
        windows: Arc<Vec<WindowInfo>>,
        icon_targets: DockIconTargets,
        shell_pid: u32,
        config_path: PathBuf,
    }

    /// A Dock on another display (`Show Dock on: All Displays`), on its own thread: its own
    /// window, glass, strip, hide rule and icons. The main Dock tells it the windows, the
    /// settings and the kept apps; it asks the main Dock for window animations and the rest.
    fn run_other_dock(seed: OtherSeed) -> anyhow::Result<()> {
        let OtherSeed {
            link,
            appearance,
            os_dark,
            replace_taskbar,
            reserve_appbar,
            model,
            windows,
            icon_targets,
            shell_pid,
            config_path,
        } = seed;
        let Some(mut monitor) = display_metrics(&link.device) else {
            // The display went away before its Dock came up.
            link.ask(DockRequest::Gone(link.device.clone()));
            return Ok(());
        };
        let theme = dock_theme(appearance, os_dark);
        let dock_pos = appearance.dock.position;
        let (cw, ch) = dock_canvas(
            model.items().len(),
            model.utilities().len(),
            &theme,
            monitor,
            dock_pos,
        );
        let initial_rect = DockApp::compute_window_rect(
            dock_anchor_for(monitor, replace_taskbar, None, dock_pos),
            cw,
            ch,
            dock_pos,
        );
        let mut window = match LayeredDockWindow::create(initial_rect) {
            Ok(window) => window,
            Err(err) => {
                link.ask(DockRequest::Gone(link.device.clone()));
                return Err(err).context("failed to create a Dock window");
            }
        };
        let mut appbar = Win32AppBarHost::on_edge(window.hwnd(), AppBarEdge::from(dock_pos));
        if appearance.dock.hide_mode.reserves() {
            let _ = appbar.reserve(DockApp::reserved_height(&theme), monitor.screen_rect);
            monitor = display_metrics(&link.device).unwrap_or(monitor);
        }
        let rect = DockApp::compute_window_rect(
            dock_anchor_for(monitor, replace_taskbar, appbar.reserved(), dock_pos),
            cw,
            ch,
            dock_pos,
        );
        let device = link.device.clone();
        let wake = window.ipc_wake_handle();
        let mut app = DockApp::new(
            &window,
            DockParts {
                shell_pid,
                config_path,
                reserve_appbar,
                replace_taskbar,
                theme,
                appearance,
                os_dark,
                monitor,
                rect,
                model,
                windows,
                icon_targets,
                appbar,
            },
            DockRole::Other(link),
        );
        app.refresh_windows();
        app.ensure_all_icons(false);
        if let DockRole::Other(link) = &app.role {
            link.ask(DockRequest::Started {
                device: device.clone(),
                wake,
                capture: window.capture_source(),
            });
        }
        app.render_and_present(&mut window);
        app.sync_icon_targets(&window);
        app.look_for_cover();
        app.update_visibility(&mut window);
        diag_log(&format!(
            "started a Dock on {device}: monitor={:?} dock_rect={:?} items={}",
            app.monitor.screen_rect,
            app.window_rect,
            app.model.items().len(),
        ));
        app.icon_targets.watch(wake);
        let hwnd = window.dock_hwnd_raw();
        window.run_event_loop(&mut app);
        app.icon_targets.unwatch(wake);
        // Its windows go into the main Dock again.
        app.icon_targets.remove_other(app.monitor.screen_rect);
        app.icon_targets.forget_dock(hwnd);
        forget_dock_glass(wake);
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::{
            BarCapture, CARD_LOST, LOST_SOON, MOST_LOSSES, ShownFrames, WITHOUT_ADMIN, anew_args,
            bar_capture, dock_needs_frame, losses_in_a_row,
        };
        use std::time::Duration;

        /// Told once not to ask for an administrator's rights, it does not go on that way.
        #[test]
        fn a_restart_keeps_the_arguments_but_not_the_one_for_once() {
            let started = |args: &[&str]| args.iter().map(ToString::to_string).collect::<Vec<_>>();
            let plain = started(&["--config", "x.json", "--dark"]);
            let once = started(&["--config", "x.json", "--dark", WITHOUT_ADMIN]);
            assert_eq!(anew_args(plain.clone().into_iter(), false, 0), plain);
            assert_eq!(anew_args(plain.clone().into_iter(), true, 0), once);
            assert_eq!(anew_args(once.clone().into_iter(), true, 0), once);
            assert_eq!(anew_args(once.into_iter(), false, 0), plain);
        }

        /// A driver that does not last with Mako running: it starts anew a few times, not for ever.
        #[test]
        fn a_card_lost_over_and_over_is_not_followed_for_ever() {
            let soon = Duration::from_secs(20);
            let mut args = vec!["--dark".to_string()];
            for losses in 1..=MOST_LOSSES {
                assert_eq!(losses_in_a_row(args.clone().into_iter(), soon), Some(losses));
                args = anew_args(args.into_iter(), false, losses);
                assert_eq!(args.iter().filter(|arg| *arg == CARD_LOST).count(), losses);
            }
            assert_eq!(losses_in_a_row(args.clone().into_iter(), soon), None);
            // One that had it for long lost it for a reason of its own.
            assert_eq!(losses_in_a_row(args.clone().into_iter(), LOST_SOON), Some(1));
            // And one the user starts anew has no past.
            assert_eq!(anew_args(args.into_iter(), false, 0), ["--dark"]);
        }

        #[test]
        fn a_menu_bar_shares_the_capture_of_the_dock_on_its_display() {
            assert_eq!(bar_capture(Some((true, Some(7)))), BarCapture::Share(7));
            assert_eq!(
                bar_capture::<i32>(Some((false, None))),
                BarCapture::Wait,
                "its Dock is on the way: no second capture meanwhile"
            );
            assert_eq!(
                bar_capture::<i32>(Some((true, None))),
                BarCapture::Own,
                "a Dock without one"
            );
            assert_eq!(bar_capture::<i32>(None), BarCapture::Own, "no Dock there");
        }

        #[test]
        fn a_frame_counts_as_shown_once_and_for_as_long_as_it_stayed() {
            let mut shown = ShownFrames::default();
            // What was there before the motion, long since, is no part of it. Then: one a refresh,
            // two between two looks, and one that stayed three refreshes.
            for seen in [(10, 100), (11, 400), (12, 401), (12, 401), (14, 403), (15, 406)] {
                shown.saw(seen);
            }
            assert_eq!((shown.frames, shown.refreshes, shown.longest), (4, 6, 3));
            // The counts wrap.
            let mut shown = ShownFrames::default();
            for seen in [(u32::MAX - 1, 5), (u32::MAX, u32::MAX), (0, 0)] {
                shown.saw(seen);
            }
            assert_eq!((shown.frames, shown.refreshes, shown.longest), (1, 1, 1));
        }

        #[test]
        fn still_dock_is_not_rendered_for_bar_only_ticks() {
            assert!(!dock_needs_frame(false, false, false));
        }

        #[test]
        fn moving_dock_is_rendered() {
            assert!(dock_needs_frame(true, false, false));
            assert!(dock_needs_frame(true, true, false));
        }

        #[test]
        fn settled_frame_lands_after_the_dock_stops() {
            assert!(dock_needs_frame(false, true, false));
        }

        #[test]
        fn dock_wake_owes_a_frame() {
            assert!(dock_needs_frame(false, false, true));
        }
    }
}
