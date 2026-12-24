//! Native Mako Media application host (`mako-media.exe`) built on `MakoAppWindow`.
//!
//! Coordinates:
//! - [`crate::media::FfmpegMediaBackend`] (demux + `D3D11VA` zero-copy video + audio decode)
//! - [`crate::media::VideoPresenter`] (`SwapChainLayer` below Mako's translucent UI overlay)
//! - [`crate::media::WasapiAudioSink`] + [`media_core::MasterClock`] + [`media_core::FrameScheduler`]
//! - [`crate::media::SubtitleEngine`] + sidecar auto-discovery + embedded subtitle messages
//! - [`crate::media::ThumbnailWorker`] + [`media_core::ScrubPreviewState`]
//! - Mako's single native Liquid Glass menu (`show_glass_menu` + `GlassMenuEntry`)
//! - Persisted [`media_core::MediaPreferences`] (`%APPDATA%\MakoShell\media.json`) and live theme/DPI

pub(crate) mod layout;
pub(crate) mod scene;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mako_chrome::{ChromeAction, ChromeAnimation, ChromeHitTarget};
use mako_ui::motion::{DampedSpring, MotionPreference, SpringSpec};
use mako_ui::tokens::ThemeTokens;
use mako_ui::widgets::chrome::Lights;
use media_core::playback::PLAYBACK_SPEED_PRESETS;
use media_core::{
    AspectRatioMode, AudioFormat, AudioSink, BackendEvent, DecodeLimits, DecoderMode,
    FrameDecision, FrameScheduler, MasterClock, MediaBackend, MediaError, MediaMetadata,
    MediaPreferences, PREVIOUS_RESTART_THRESHOLD_US, PlaybackEffect, PlaybackSession,
    PlaybackSpeed, PlaybackState, Playlist, PreviousAction, RepeatMode, ScrubAction,
    ScrubPreviewState, SeekTarget, SubtitleFormat, SubtitleStyle, SyncSource, TrackId,
    TrackInventory, TrackSelection, TransportCommand, VideoSink, discover_sidecar_subtitles,
};
use shell_core::i18n::{Language, MediaStrings, fill, media_strings_in};
use shell_core::{
    Appearance, DockConfig, DockTheme, MonitorMetrics, ScreenRect, set_active_language,
};
use shell_ipc::MediaMessage;
use shell_ports::{FontSourcePort, PortError, SystemFonts};
use shell_ui::{AnchorPlacement, GlassMenuEntry, GlassMenuIcon};
use windows::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, SetThreadExecutionState};

use self::layout::{Control, Layout, LayoutInput, PLAYLIST_ROW_H_DIP, format_speed};
use self::scene::{MediaScene, MediaView};
use crate::app_kit::file_dialog::pick_open_path;
use crate::app_kit::input::system_prefers_reduced_motion;
use crate::app_window::{
    AppWakeHandle, AppWindowConfig, AppWindowEvent, AppWindowHandler, MakoAppWindow, ModalTask,
    WinCursor, WinModifiers, standard_chrome_hit_test, vk, windows_apps_use_dark_theme,
};
use crate::dpi::pointer_monitor_metrics;
use crate::finder_fonts::Win32FontSource;
use crate::finder_ipc::MediaIpcServer;
use crate::finder_window::{
    MenuCapture, refresh_menu_capture_wallpaper, start_menu_capture, wait_for_menu_capture,
};
use crate::glass_menu::{GlassBackdropContext, show_glass_menu};
use crate::media::{
    AdaptiveMediaBackend, DecodedVideoFrame, MediaSmtcPublisher, SmtcCommand, SmtcMetadata,
    SmtcNavCaps, SmtcPlaybackState, SubtitleEngine, ThumbnailWorker, VideoPresenter,
    WasapiAudioSink,
};
use crate::settings::{default_dock_config_path, dock_config_path};
use crate::system_ui_language;

const DEFAULT_SIZE: (f32, f32) = (1040.0, 640.0);
const PREFS_FILE: &str = "media.json";
const HUD_IDLE_HIDE_DELAY: Duration = Duration::from_millis(2_600);
const DISPLAY_PERIOD_60HZ_US: i64 = 16_667;
const PRESENT_ATTEMPTS: u8 = 3;

const MEDIA_FILE_PATTERN: &str = "*.mkv;*.mp4;*.m4v;*.mov;*.webm;*.avi;*.ts;*.m2ts;*.flv;*.wmv;*.mp3;*.flac;*.opus;*.ogg;*.m4a;*.aac;*.wav;*.wma";
const SUBTITLE_FILE_PATTERN: &str = "*.srt;*.vtt;*.ass;*.ssa";

// Win32 virtual key codes not already listed in `app_window::vk`.
const VK_BACK: u16 = 0x08;
const VK_RETURN: u16 = 0x0D;
const VK_C: u16 = b'C' as u16;
const VK_F: u16 = b'F' as u16;
const VK_J: u16 = b'J' as u16;
const VK_K: u16 = b'K' as u16;
const VK_L: u16 = b'L' as u16;
const VK_M: u16 = b'M' as u16;
const VK_O: u16 = b'O' as u16;
const VK_P: u16 = b'P' as u16;
const VK_OEM_COMMA: u16 = 0xBC;
const VK_OEM_PERIOD: u16 = 0xBE;
const VK_OEM_4: u16 = 0xDB; // '['
const VK_OEM_6: u16 = 0xDD; // ']'

// Glass menu command IDs.
const CMD_PLAY_PAUSE: u32 = 1;
const CMD_STOP: u32 = 2;
const CMD_OPEN_FILE: u32 = 3;
const CMD_LOAD_SUBTITLE: u32 = 4;
const CMD_STEP_FWD: u32 = 5;
const CMD_STEP_BACK: u32 = 6;
const CMD_FULLSCREEN: u32 = 7;
const CMD_TOGGLE_PLAYLIST: u32 = 8;
const CMD_TOGGLE_SHUFFLE: u32 = 9;
const CMD_TOGGLE_HW_DECODE: u32 = 10;
const CMD_REPEAT_OFF: u32 = 11;
const CMD_REPEAT_ALL: u32 = 12;
const CMD_REPEAT_ONE: u32 = 13;
const CMD_AV_OFFSET_MINUS: u32 = 14;
const CMD_AV_OFFSET_PLUS: u32 = 15;
const CMD_AV_OFFSET_RESET: u32 = 16;
const CMD_SUB_DELAY_MINUS: u32 = 17;
const CMD_SUB_DELAY_PLUS: u32 = 18;
const CMD_SUB_DELAY_RESET: u32 = 19;
const CMD_SUBTITLE_OFF: u32 = 20;
const CMD_ASPECT_BASE: u32 = 100;
const CMD_SPEED_BASE: u32 = 200;
const CMD_AUDIO_TRACK_BASE: u32 = 1_000;
const CMD_SUBTITLE_TRACK_BASE: u32 = 2_000;
const CMD_CHAPTER_BASE: u32 = 4_000;

/// `%APPDATA%\MakoShell\media.json`.
pub fn default_media_prefs_path() -> PathBuf {
    default_dock_config_path().with_file_name(PREFS_FILE)
}

fn load_media_prefs(path: &Path) -> MediaPreferences {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| MediaPreferences::from_json_str(&raw).ok())
        .unwrap_or_default()
}

fn save_media_prefs(path: &Path, prefs: &MediaPreferences) {
    if let Ok(json) = prefs.to_json_pretty() {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, json);
    }
}

fn load_shell_appearance() -> Appearance {
    DockConfig::load_or_create(&dock_config_path())
        .map(|cfg| cfg.appearance())
        .unwrap_or_default()
}

fn unix_secs_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn centered_rect(primary: MonitorMetrics) -> ScreenRect {
    let wa = primary.work_area;
    let s = primary.dpi_scale.clamp(1.0, 2.5);
    let w = (DEFAULT_SIZE.0 * s).round().min(wa.width as f32 - 40.0) as i32;
    let h = (DEFAULT_SIZE.1 * s).round().min(wa.height as f32 - 40.0) as i32;
    ScreenRect::new(
        wa.x + (wa.width - w) / 2,
        wa.y + (wa.height - h) / 2,
        w.max(640),
        h.max(400),
    )
}

/// Keeps the display awake strictly during active video playback (`ES_DISPLAY_REQUIRED`) and
/// releases immediately on pause, idle, audio-only, or Drop.
struct DisplaySleepGuard {
    active: bool,
}

impl DisplaySleepGuard {
    const fn new() -> Self {
        Self { active: false }
    }

    fn set_inhibit(&mut self, inhibit: bool) {
        if self.active == inhibit {
            return;
        }
        self.active = inhibit;
        let flags = if inhibit {
            ES_CONTINUOUS | ES_DISPLAY_REQUIRED
        } else {
            ES_CONTINUOUS
        };
        // SAFETY: Standard Win32 thread execution state toggle for video playback.
        unsafe {
            let _ = SetThreadExecutionState(flags);
        }
    }
}

impl Drop for DisplaySleepGuard {
    fn drop(&mut self) {
        self.set_inhibit(false);
    }
}

/// Spring bundle driving HUD auto-hide, knob swell, and playlist slide (settles to 0% GPU idle).
#[derive(Debug, Clone)]
pub(crate) struct MediaMotion {
    pub hud_alpha: DampedSpring,
    pub seek_knob: DampedSpring,
    pub vol_knob: DampedSpring,
    pub playlist_slide: DampedSpring,
}

impl MediaMotion {
    pub(crate) fn new() -> Self {
        Self {
            hud_alpha: DampedSpring::new(1.0, SpringSpec::CONTROL_POP),
            seek_knob: DampedSpring::new(0.0, SpringSpec::LIQUID_MORPH),
            vol_knob: DampedSpring::new(0.0, SpringSpec::LIQUID_MORPH),
            playlist_slide: DampedSpring::new(0.0, SpringSpec::SWITCH_POSITION),
        }
    }

    pub(crate) fn step(&mut self, dt: f32, pref: MotionPreference) -> bool {
        let mut changed = false;
        changed |= self.hud_alpha.step_with_motion(dt, pref);
        changed |= self.seek_knob.step_with_motion(dt, pref);
        changed |= self.vol_knob.step_with_motion(dt, pref);
        changed |= self.playlist_slide.step_with_motion(dt, pref);
        changed
    }

    pub(crate) fn is_moving(&self) -> bool {
        self.hud_alpha.is_moving()
            || self.seek_knob.is_moving()
            || self.vol_knob.is_moving()
            || self.playlist_slide.is_moving()
    }
}

enum PickerResult {
    MediaFile(PathBuf),
    SubtitleFile(PathBuf),
}

#[derive(Clone, Copy)]
enum DragTarget {
    SeekBar,
    Volume,
}

#[derive(Clone, Copy)]
enum PendingMenuKind {
    Context {
        anchor: (f32, f32),
    },
    Subtitles {
        anchor: (f32, f32),
        placement: AnchorPlacement,
    },
    Speed {
        anchor: (f32, f32),
    },
    Options {
        anchor: (f32, f32),
    },
}

/// Runs the native Mako Media application (`mako-media.exe`).
pub fn run_media_app(initial_paths: Vec<PathBuf>) -> Result<(), PortError> {
    let appearance = load_shell_appearance();
    let os_dark = windows_apps_use_dark_theme();
    let host_dark = appearance.interface.dark(os_dark);
    let system_lang = system_ui_language();
    let resolved_lang = appearance.menu_bar.language.resolve(system_lang);
    set_active_language(resolved_lang);

    let prefs_path = default_media_prefs_path();
    let prefs = load_media_prefs(&prefs_path);
    let primary = pointer_monitor_metrics();
    let rect = centered_rect(primary);
    let fonts: SystemFonts = Win32FontSource.load_ui_fonts();

    let mut window = MakoAppWindow::create(&AppWindowConfig::media(rect, host_dark, true))?;
    window.set_title(media_strings_in(resolved_lang).app_title);

    let (ipc_tx, ipc_rx) = mpsc::channel();
    let _ipc_server = MediaIpcServer::start(ipc_tx, window.wake_handle());

    let mut app = MediaApp::new(
        &fonts,
        &mut window,
        appearance,
        os_dark,
        system_lang,
        prefs,
        prefs_path,
        ipc_rx,
    );

    if !initial_paths.is_empty() {
        app.open_paths(&initial_paths, false);
    }

    app.paint(&mut window);
    window.run_event_loop(&mut app);
    app.shutdown();
    Ok(())
}

struct MediaApp {
    // Platform & visual hosts
    scene: MediaScene,
    presenter: Option<VideoPresenter>,
    backend: AdaptiveMediaBackend,
    audio_sink: WasapiAudioSink,
    subtitles: SubtitleEngine,
    thumb_worker: ThumbnailWorker,
    menu_capture: Option<MenuCapture>,
    smtc: Option<MediaSmtcPublisher>,
    sleep_guard: DisplaySleepGuard,
    wake_handle: AppWakeHandle,

    // Domain models
    session: PlaybackSession,
    playlist: Playlist,
    clock: MasterClock,
    scheduler: FrameScheduler,
    scrub: ScrubPreviewState,
    metadata: MediaMetadata,
    tracks: TrackInventory,
    selection: TrackSelection,
    prefs: MediaPreferences,
    prefs_path: PathBuf,
    subtitle_style: SubtitleStyle,

    // Appearance, localization & chrome
    appearance: Appearance,
    os_dark: bool,
    system_lang: Language,
    lang: Language,
    tokens: ThemeTokens,
    os_reduced_motion: bool,
    lights: Lights,
    chrome_anim: ChromeAnimation,
    motion: MediaMotion,
    playlist_open: bool,
    playlist_scroll_px: f32,

    // Pointer / keyboard / animation state
    width: u32,
    height: u32,
    dpi_scale: f32,
    layout: Layout,
    pixels: Vec<u32>,
    hovered: Option<Control>,
    pressed: Option<Control>,
    focused: Option<Control>,
    dragging: Option<DragTarget>,
    last_pointer: (f32, f32),
    last_pointer_activity: Instant,
    start_instant: Instant,
    last_tick: Instant,
    last_video_frame: Option<DecodedVideoFrame>,
    status_notice: Option<(String, Instant)>,
    pending_menu: Option<PendingMenuKind>,
    pending_modal_cmd: Rc<RefCell<Option<u32>>>,
    dirty: bool,
    present_failures: u8,
    closing: bool,

    // Async channels
    ipc_rx: Receiver<MediaMessage>,
    smtc_rx: Option<Receiver<SmtcCommand>>,
    picker_tx: Sender<PickerResult>,
    picker_rx: Receiver<PickerResult>,
}

impl MediaApp {
    #[allow(clippy::too_many_arguments)]
    fn new(
        fonts: &SystemFonts,
        window: &mut MakoAppWindow,
        appearance: Appearance,
        os_dark: bool,
        system_lang: Language,
        prefs: MediaPreferences,
        prefs_path: PathBuf,
        ipc_rx: Receiver<MediaMessage>,
    ) -> Self {
        let (width, height, dpi_scale) = window.client_size_and_dpi();
        let lang = appearance.menu_bar.language.resolve(system_lang);
        let tokens = ThemeTokens::from_appearance(&appearance, os_dark);
        let wake_handle = window.wake_handle();
        let menu_capture = window.ensure_dcomp_ctx().as_deref().map(start_menu_capture);
        let (smtc, smtc_rx) = match MediaSmtcPublisher::new(window.hwnd(), wake_handle) {
            Some((publisher, rx)) => (Some(publisher), Some(rx)),
            None => (None, None),
        };

        let mut presenter = VideoPresenter::new(width.max(1), height.max(1), false).ok();
        let d3d11_device = presenter.as_ref().map(|p| p.device().clone());
        if let Some(p) = presenter.as_mut() {
            let _ = p.attach_to_window(window);
            p.set_aspect_mode(prefs.aspect_ratio);
            let _ = p.set_layer_visible(false);
        }

        let wake_for_backend = wake_handle;
        let wake_cb: crate::media::WakeCallback = Arc::new(move || wake_for_backend.wake());
        let backend =
            AdaptiveMediaBackend::new(d3d11_device).with_event_waker(Arc::clone(&wake_cb));
        let thumb_worker = ThumbnailWorker::new(Some(wake_cb));

        let mut session = PlaybackSession::new();
        let _ = session.apply(TransportCommand::SetVolume(prefs.volume));
        let _ = session.apply(TransportCommand::SetMuted(prefs.muted));
        let _ = session.apply(TransportCommand::SetSpeed(prefs.speed));
        let _ = session.apply(TransportCommand::SetAvOffsetMs(prefs.av_offset_ms));

        let mut playlist = Playlist::new();
        playlist.set_repeat_mode(prefs.repeat);
        playlist.set_shuffle(prefs.shuffle, unix_secs_now().max(1));

        let mut clock = MasterClock::new(SyncSource::AudioMaster);
        clock.set_av_offset_ms(prefs.av_offset_ms);
        clock.set_speed(session.speed(), 0);

        let mut audio_sink = WasapiAudioSink::new();
        audio_sink.set_gain(session.volume(), session.is_muted());
        audio_sink.set_speed(session.speed());

        let now = Instant::now();
        let (picker_tx, picker_rx) = mpsc::channel();
        let layout = Layout::compute(LayoutInput {
            width,
            height,
            dpi_scale,
            full_screen: window.is_full_screen(),
            has_media: false,
            has_video: false,
            hud_alpha: 1.0,
            playlist_progress: 0.0,
            playlist_len: 0,
            playlist_scroll_px: 0.0,
        });

        let lights = Lights::default();
        let chrome_anim = ChromeAnimation::from_state(&lights.state);
        Self {
            scene: MediaScene::new(fonts),
            presenter,
            backend,
            audio_sink,
            subtitles: SubtitleEngine::new(),
            thumb_worker,
            menu_capture,
            smtc,
            sleep_guard: DisplaySleepGuard::new(),
            wake_handle,
            session,
            playlist,
            clock,
            scheduler: FrameScheduler::default(),
            scrub: ScrubPreviewState::new(),
            metadata: MediaMetadata::default(),
            tracks: TrackInventory::default(),
            selection: TrackSelection::default(),
            prefs,
            prefs_path,
            subtitle_style: SubtitleStyle::default(),
            appearance,
            os_dark,
            system_lang,
            lang,
            tokens,
            os_reduced_motion: system_prefers_reduced_motion(),
            lights,
            chrome_anim,
            motion: MediaMotion::new(),
            playlist_open: false,
            playlist_scroll_px: 0.0,
            width,
            height,
            dpi_scale,
            layout,
            pixels: vec![0u32; (width as usize).saturating_mul(height as usize)],
            hovered: None,
            pressed: None,
            focused: None,
            dragging: None,
            last_pointer: (0.0, 0.0),
            last_pointer_activity: now,
            start_instant: now,
            last_tick: now,
            last_video_frame: None,
            status_notice: None,
            pending_menu: None,
            pending_modal_cmd: Rc::new(RefCell::new(None)),
            dirty: true,
            present_failures: 0,
            closing: false,
            ipc_rx,
            smtc_rx,
            picker_tx,
            picker_rx,
        }
    }

    fn strings(&self) -> &'static MediaStrings {
        media_strings_in(self.lang)
    }

    fn motion_pref(&self) -> MotionPreference {
        MotionPreference::from_reduced(self.os_reduced_motion || self.appearance.reduce_motion)
    }

    fn mono_us(&self) -> i64 {
        self.start_instant.elapsed().as_micros() as i64
    }

    fn decode_limits(&self) -> DecodeLimits {
        DecodeLimits {
            allow_hardware_decode: self.prefs.hardware_decode,
            ..DecodeLimits::default()
        }
    }

    fn persist_prefs(&mut self) {
        self.prefs.volume = self.session.volume().as_f32();
        self.prefs.muted = self.session.is_muted();
        self.prefs.speed = self.session.speed().as_f32();
        self.prefs.av_offset_ms = self.session.av_offset_ms();
        self.prefs.repeat = self.playlist.repeat_mode();
        self.prefs.shuffle = self.playlist.is_shuffle();
        if let (Some(src), Some(dur)) = (self.session.source(), self.session.duration_us()) {
            self.prefs.record_resume(
                &src.to_string_lossy(),
                self.session.position_us(),
                dur,
                unix_secs_now(),
            );
        }
        save_media_prefs(&self.prefs_path, &self.prefs);
    }

    fn open_paths(&mut self, paths: &[PathBuf], enqueue: bool) {
        let mut media_paths = Vec::new();
        let mut sub_paths = Vec::new();
        for p in paths {
            if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
                let sf = SubtitleFormat::from_extension(ext);
                if !matches!(sf, SubtitleFormat::Unknown) && !sf.is_bitmap() {
                    sub_paths.push((p.clone(), sf));
                    continue;
                }
            }
            media_paths.push(p.clone());
        }

        if !sub_paths.is_empty()
            && media_paths.is_empty()
            && self.session.state().has_loaded_media()
        {
            for (path, format) in sub_paths {
                self.attach_and_select_external_subtitle(path, format);
            }
            self.dirty = true;
            return;
        }

        if media_paths.is_empty() {
            return;
        }
        let entries: Vec<(PathBuf, String)> = media_paths
            .iter()
            .map(|p| {
                let name = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_string();
                (p.clone(), name)
            })
            .collect();
        if enqueue && !self.playlist.is_empty() {
            for (path, name) in entries {
                self.playlist.push(path, name);
            }
            self.dirty = true;
            return;
        }
        self.persist_prefs();
        self.playlist.replace_all(entries, unix_secs_now().max(1));
        if let Some(first) = self.playlist.current().map(|i| i.source.clone()) {
            self.dispatch_command(TransportCommand::Open {
                path: first,
                autoplay: true,
            });
        }
    }

    fn attach_and_select_external_subtitle(&mut self, path: PathBuf, format: SubtitleFormat) {
        let title = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(ToString::to_string);
        let id = self
            .tracks
            .add_external_subtitle(path.clone(), format, None, title);
        if self.selection.select_subtitle(&self.tracks, Some(id))
            && self.subtitles.load_external_file(&path, format).is_ok()
        {
            self.backend.select_subtitle_track(None);
            self.scene.invalidate_subtitles();
            self.dirty = true;
        }
    }

    fn dispatch_command(&mut self, cmd: TransportCommand) {
        let now_us = self.mono_us();
        let effect = self.session.apply(cmd);
        match effect {
            PlaybackEffect::None => {}
            PlaybackEffect::Open { path, generation } => {
                self.audio_sink.pause();
                self.audio_sink.flush();
                self.subtitles.clear();
                self.scene.invalidate_subtitles();
                self.last_video_frame = None;
                self.scheduler.reset();
                self.scrub.reset();
                self.metadata = MediaMetadata::default();
                self.tracks = TrackInventory::default();
                self.selection = TrackSelection::default();
                self.clock.reset_for_seek(0, now_us);
                self.clock.set_paused(true, now_us);
                let limits = self.decode_limits();
                self.backend.open(&path, generation, &limits);
                self.thumb_worker.open(&path, limits);
                self.dirty = true;
            }
            PlaybackEffect::ResumeBackend => {
                self.backend.play();
                self.audio_sink.resume();
                self.clock.set_paused(false, now_us);
                self.last_pointer_activity = Instant::now();
                self.dirty = true;
            }
            PlaybackEffect::PauseBackend => {
                self.backend.pause();
                self.audio_sink.pause();
                self.clock.set_paused(true, now_us);
                self.persist_prefs();
                self.dirty = true;
            }
            PlaybackEffect::StopBackend => {
                self.persist_prefs();
                self.backend.close();
                self.audio_sink.pause();
                self.audio_sink.flush();
                self.thumb_worker.close();
                self.subtitles.clear();
                self.scene.invalidate_subtitles();
                self.last_video_frame = None;
                if let Some(p) = self.presenter.as_mut() {
                    p.clear();
                    let _ = p.set_layer_visible(false);
                }
                self.metadata = MediaMetadata::default();
                self.tracks = TrackInventory::default();
                self.selection = TrackSelection::default();
                self.clock.set_paused(true, now_us);
                self.dirty = true;
            }
            PlaybackEffect::SeekBackend {
                target_us,
                generation,
            } => {
                self.audio_sink.flush();
                self.scheduler.on_seek();
                self.clock.reset_for_seek(target_us, now_us);
                self.backend.seek(target_us, generation);
                if matches!(self.session.state(), PlaybackState::Playing) {
                    self.backend.play();
                    self.audio_sink.resume();
                    self.clock.set_paused(false, now_us);
                }
                self.dirty = true;
            }
            PlaybackEffect::StepFrame { forward } => {
                self.audio_sink.pause();
                self.clock.set_paused(true, now_us);
                self.backend.step_frame(forward);
                self.dirty = true;
            }
            PlaybackEffect::UpdateAudioGain { volume, muted } => {
                self.audio_sink.set_gain(volume, muted);
                self.dirty = true;
            }
            PlaybackEffect::UpdateSpeed(speed) => {
                self.backend.set_speed(speed);
                self.audio_sink.set_speed(speed);
                self.clock.set_speed(speed, now_us);
                self.dirty = true;
            }
            PlaybackEffect::UpdateAvOffsetMs(offset_ms) => {
                self.clock.set_av_offset_ms(offset_ms);
                self.dirty = true;
            }
        }
    }

    fn play_previous_item(&mut self) {
        match self
            .playlist
            .previous(self.session.position_us(), PREVIOUS_RESTART_THRESHOLD_US)
        {
            PreviousAction::RestartCurrent => {
                self.dispatch_command(TransportCommand::Seek(SeekTarget::AbsoluteUs(0)));
            }
            PreviousAction::SelectIndex(_) => {
                if let Some(item) = self.playlist.current() {
                    let path = item.source.clone();
                    self.dispatch_command(TransportCommand::Open {
                        path,
                        autoplay: true,
                    });
                }
            }
            PreviousAction::None => {}
        }
    }

    fn play_next_item(&mut self) {
        if self.playlist.next_manual().is_some()
            && let Some(item) = self.playlist.current()
        {
            let path = item.source.clone();
            self.dispatch_command(TransportCommand::Open {
                path,
                autoplay: true,
            });
        }
    }

    fn select_subtitle_by_id(&mut self, id: Option<TrackId>) {
        if !self.selection.select_subtitle(&self.tracks, id) {
            return;
        }
        self.subtitles.clear();
        self.scene.invalidate_subtitles();
        match id {
            None => {
                self.backend.select_subtitle_track(None);
            }
            Some(tid) => {
                if let Some(info) = self.tracks.subtitles.iter().find(|t| t.id == tid).cloned() {
                    if let Some(ext_path) = info.external_path {
                        self.backend.select_subtitle_track(None);
                        let _ = self.subtitles.load_external_file(&ext_path, info.format);
                    } else {
                        self.backend.select_subtitle_track(Some(tid));
                    }
                }
            }
        }
        self.dirty = true;
    }

    fn select_audio_by_id(&mut self, id: Option<TrackId>) {
        if self.selection.select_audio(&self.tracks, id) {
            self.backend.select_audio_track(id);
            self.dirty = true;
        }
    }

    fn spawn_file_picker(&self, subtitles: bool) {
        let tx = self.picker_tx.clone();
        let wake = self.wake_handle;
        let label = if subtitles {
            self.strings().filter_subtitle_files.to_string()
        } else {
            self.strings().filter_media_files.to_string()
        };
        let pattern = if subtitles {
            SUBTITLE_FILE_PATTERN
        } else {
            MEDIA_FILE_PATTERN
        };
        let _ = std::thread::Builder::new()
            .name("mako-media-picker".into())
            .spawn(move || {
                if let Some(path) = pick_open_path(&[(label.as_str(), pattern)]) {
                    let msg = if subtitles {
                        PickerResult::SubtitleFile(path)
                    } else {
                        PickerResult::MediaFile(path)
                    };
                    let _ = tx.send(msg);
                    wake.wake();
                }
            });
    }

    fn drain_async_channels(&mut self, window: &mut MakoAppWindow) {
        // 1. File picker completions.
        while let Ok(res) = self.picker_rx.try_recv() {
            match res {
                PickerResult::MediaFile(path) => self.open_paths(&[path], false),
                PickerResult::SubtitleFile(path) => {
                    let fmt = path
                        .extension()
                        .and_then(|e| e.to_str())
                        .map_or(SubtitleFormat::Srt, SubtitleFormat::from_extension);
                    self.attach_and_select_external_subtitle(path, fmt);
                }
            }
        }

        // 2. Single-instance IPC messages.
        while let Ok(msg) = self.ipc_rx.try_recv() {
            match msg {
                MediaMessage::Focus => window.focus_and_restore(),
                MediaMessage::OpenFiles { paths, enqueue } => {
                    self.open_paths(&paths, enqueue);
                    window.focus_and_restore();
                }
                MediaMessage::TogglePlayPause => {
                    self.dispatch_command(TransportCommand::TogglePlayPause);
                }
                MediaMessage::AppearanceChanged { appearance } => {
                    self.apply_appearance(window, appearance);
                }
                MediaMessage::LanguageChanged { language } => {
                    self.lang = language;
                    set_active_language(language);
                    self.update_window_title(window);
                    self.dirty = true;
                }
                MediaMessage::Quit => {
                    self.closing = true;
                    window.request_close();
                }
            }
        }

        // 2b. System Media Transport Controls (media keys, Dynamic Island, Control Center).
        let mut smtc_cmds = Vec::new();
        if let Some(rx) = &self.smtc_rx {
            while let Ok(cmd) = rx.try_recv() {
                smtc_cmds.push(cmd);
            }
        }
        for cmd in smtc_cmds {
            match cmd {
                SmtcCommand::Play => self.dispatch_command(TransportCommand::Play),
                SmtcCommand::Pause => self.dispatch_command(TransportCommand::Pause),
                SmtcCommand::Stop => self.dispatch_command(TransportCommand::Stop),
                SmtcCommand::Next => self.play_next_item(),
                SmtcCommand::Previous => self.play_previous_item(),
                SmtcCommand::FastForward => {
                    self.dispatch_command(TransportCommand::Seek(SeekTarget::RelativeUs(
                        10_000_000,
                    )));
                }
                SmtcCommand::Rewind => {
                    self.dispatch_command(TransportCommand::Seek(SeekTarget::RelativeUs(
                        -10_000_000,
                    )));
                }
                SmtcCommand::SeekUs(pos_us) => {
                    self.dispatch_command(TransportCommand::Seek(SeekTarget::AbsoluteUs(pos_us)));
                }
            }
        }

        // 3. Embedded subtitle messages from FFmpeg demuxer.
        let cur_gen = self.session.seek_generation();
        let mut sub_msgs = Vec::new();
        self.backend.drain_subtitle_messages(&mut sub_msgs);
        for msg in sub_msgs {
            self.subtitles.apply_embedded_message(msg, cur_gen);
            self.dirty = true;
        }

        // 4. Backend lifecycle events.
        let mut events = Vec::new();
        self.backend.poll_events(&mut events);
        for ev in events {
            self.handle_backend_event(window, ev);
        }
    }

    fn handle_backend_event(&mut self, window: &mut MakoAppWindow, event: BackendEvent) {
        let now_us = self.mono_us();
        match event {
            BackendEvent::Opened(opened) => {
                if !self.session.on_loaded(
                    opened.generation,
                    opened.metadata.duration_us,
                    opened.metadata.has_video,
                    opened.metadata.has_audio,
                ) {
                    return;
                }
                self.metadata = opened.metadata;
                self.tracks = opened.tracks;

                // Auto-discover external sidecar subtitles next to the media file.
                if let Some(src) = self.session.source() {
                    for sc in discover_sidecar_subtitles(src) {
                        self.tracks.add_external_subtitle(
                            sc.path,
                            sc.format,
                            sc.language,
                            sc.title,
                        );
                    }
                }

                self.selection = self.tracks.choose_initial_selection(
                    self.prefs.preferred_audio_lang.as_deref(),
                    self.prefs.preferred_subtitle_lang.as_deref(),
                    self.prefs.subtitles_enabled,
                );
                if let Some(sub_id) = self.selection.subtitle {
                    self.select_subtitle_by_id(Some(sub_id));
                }

                // Configure VideoPresenter & SwapChainLayer.
                if self.metadata.has_video {
                    self.recompute_layout(window);
                    if let Some(p) = self.presenter.as_mut() {
                        if let Some(vt) = self.tracks.video.first() {
                            p.set_sample_aspect_ratio(vt.sar_num, vt.sar_den);
                            p.configure(vt.width, vt.height, vt.color);
                        }
                        p.set_aspect_mode(self.prefs.aspect_ratio);
                        let _ = p.set_layer_visible(true);
                    }
                    self.sync_presenter_bounds();
                } else if let Some(p) = self.presenter.as_mut() {
                    p.clear();
                    let _ = p.set_layer_visible(false);
                }

                // Configure WASAPI audio sink and attach its lock-free producer to the backend.
                if self.metadata.has_audio {
                    let out_fmt = self
                        .tracks
                        .audio
                        .first()
                        .map(|a| AudioFormat {
                            sample_rate: a.sample_rate.clamp(8_000, 192_000),
                            channels: a.channels.clamp(1, 2),
                        })
                        .unwrap_or(AudioFormat {
                            sample_rate: 48_000,
                            channels: 2,
                        });
                    if self.audio_sink.configure(out_fmt).is_ok() {
                        if let Some(prod) = self.audio_sink.take_producer() {
                            self.backend.set_audio_producer(prod, out_fmt);
                        }
                        self.audio_sink
                            .set_gain(self.session.volume(), self.session.is_muted());
                        self.audio_sink.set_speed(self.session.speed());
                    }
                    self.clock.set_source(SyncSource::AudioMaster, now_us);
                } else {
                    self.backend.clear_audio_producer();
                    self.audio_sink.pause();
                    self.clock.set_source(SyncSource::ExternalMonotonic, now_us);
                }

                if matches!(opened.decoder_mode, DecoderMode::SoftwareFallback { .. }) {
                    self.status_notice = Some((
                        self.strings().status_software_fallback.to_string(),
                        Instant::now() + Duration::from_secs(4),
                    ));
                }

                // Resume from saved position if available.
                let resume_us = self
                    .session
                    .source()
                    .and_then(|src| self.prefs.resume_position_for(&src.to_string_lossy()));
                if let Some(pos) = resume_us {
                    self.dispatch_command(TransportCommand::Seek(SeekTarget::AbsoluteUs(pos)));
                }

                if matches!(self.session.state(), PlaybackState::Playing) {
                    self.backend.play();
                    if self.metadata.has_audio {
                        self.audio_sink.resume();
                    }
                    self.clock.set_paused(false, now_us);
                }
                self.update_window_title(window);
                self.sync_smtc(true);
                self.dirty = true;
            }
            BackendEvent::SeekCompleted {
                generation,
                position_us,
            } => {
                if self.session.on_seek_settled(generation, position_us) {
                    self.clock.reset_for_seek(position_us, now_us);
                    self.present_pending_video_frames(true);
                    self.sync_smtc(true);
                    self.dirty = true;
                }
            }
            BackendEvent::PositionUpdated {
                generation,
                position_us,
            } => {
                if self.session.on_progress(generation, position_us) {
                    self.clock.reset_for_seek(position_us, now_us);
                    self.present_pending_video_frames(true);
                    self.dirty = true;
                }
            }
            BackendEvent::Buffering(buffering) => {
                self.session.on_buffering(buffering);
                self.dirty = true;
            }
            BackendEvent::DecoderModeChanged(mode) => {
                if matches!(mode, DecoderMode::SoftwareFallback { .. }) {
                    self.status_notice = Some((
                        self.strings().status_software_fallback.to_string(),
                        Instant::now() + Duration::from_secs(4),
                    ));
                    self.dirty = true;
                }
            }
            BackendEvent::EndOfStream { generation } => {
                if self.session.on_end_of_stream(generation) {
                    self.audio_sink.pause();
                    self.clock.set_paused(true, now_us);
                    self.persist_prefs();
                    if self.playlist.next_on_eos().is_some()
                        && let Some(item) = self.playlist.current()
                    {
                        let next_path = item.source.clone();
                        self.dispatch_command(TransportCommand::Open {
                            path: next_path,
                            autoplay: true,
                        });
                    }
                    self.dirty = true;
                }
            }
            BackendEvent::Error { generation, error } => {
                if self.session.on_error(generation, error) {
                    self.audio_sink.pause();
                    self.clock.set_paused(true, now_us);
                    self.dirty = true;
                }
            }
        }
    }

    fn present_pending_video_frames(&mut self, force_first: bool) {
        let cur_gen = self.session.seek_generation();
        let now_us = self.mono_us();
        if let Some(shared) = self.audio_sink.clock_shared()
            && self.metadata.has_audio
            && matches!(self.session.state(), PlaybackState::Playing)
            && shared.written_pts_us() > 0
        {
            shared.sync_master_clock(&mut self.clock, now_us);
        }

        let clock_pts = self.clock.snapshot(now_us).pts_us;
        if matches!(self.session.state(), PlaybackState::Playing) {
            self.session
                .on_progress(cur_gen, self.clock.raw_pts_us(now_us));
        }

        for _ in 0..8 {
            let Some(meta) = self.backend.peek_video_frame_meta() else {
                break;
            };
            if force_first {
                if let Some(frame) = self.backend.pop_video_frame() {
                    self.submit_video_frame(frame);
                }
                break;
            }
            match self.scheduler.evaluate(
                meta.pts_us,
                meta.generation,
                cur_gen,
                clock_pts,
                DISPLAY_PERIOD_60HZ_US,
            ) {
                FrameDecision::DropStale | FrameDecision::DropLate { .. } => {
                    let _ = self.backend.pop_video_frame();
                }
                FrameDecision::PresentNow => {
                    if let Some(frame) = self.backend.pop_video_frame() {
                        self.submit_video_frame(frame);
                    }
                    break;
                }
                FrameDecision::WaitUs(_) => break,
            }
        }
    }

    fn submit_video_frame(&mut self, frame: DecodedVideoFrame) {
        if let Some(presenter) = self.presenter.as_mut()
            && let Some(surface) = frame.as_surface()
        {
            let _ = presenter.present_frame(&surface, frame.meta.color, 0);
        }
        self.last_video_frame = Some(frame);
    }

    fn sync_presenter_bounds(&mut self) {
        if let Some(p) = self.presenter.as_mut() {
            let sw = self.layout.stage_rect.width.max(1.0).round() as u32;
            let sh = self.layout.stage_rect.height.max(1.0).round() as u32;
            let _ = p.resize(sw, sh);
            let _ = p.set_layer_bounds(0.0, 0.0, sw as f32, sh as f32);
            if let Some(frame) = &self.last_video_frame
                && let Some(surface) = frame.as_surface()
            {
                let _ = p.present_frame(&surface, frame.meta.color, 0);
            }
        }
    }

    fn apply_appearance(&mut self, window: &mut MakoAppWindow, appearance: Appearance) {
        self.appearance = appearance;
        self.lang = appearance.menu_bar.language.resolve(self.system_lang);
        set_active_language(self.lang);
        let dark = appearance.interface.dark(self.os_dark);
        self.tokens = ThemeTokens::from_appearance(&appearance, self.os_dark);
        window.set_dark_mode(dark);
        window.set_glass(appearance.glass, dark);
        self.update_window_title(window);
        self.dirty = true;
    }

    fn update_window_title(&self, window: &MakoAppWindow) {
        let title = self.display_title();
        window.set_title(&title);
    }

    fn sync_smtc(&mut self, force_timeline: bool) {
        if self.smtc.is_none() {
            return;
        }
        let state = match self.session.state() {
            PlaybackState::Idle => SmtcPlaybackState::Closed,
            PlaybackState::Playing | PlaybackState::Buffering { .. } => SmtcPlaybackState::Playing,
            PlaybackState::Paused | PlaybackState::Loading { .. } => SmtcPlaybackState::Paused,
            PlaybackState::Ended => SmtcPlaybackState::Stopped,
            PlaybackState::Error(_) => {
                if self.session.state().has_loaded_media() {
                    SmtcPlaybackState::Stopped
                } else {
                    SmtcPlaybackState::Closed
                }
            }
        };
        let nav = SmtcNavCaps {
            can_next: self.playlist.len() > 1,
            can_prev: self.playlist.len() > 1
                || self.session.position_us() > PREVIOUS_RESTART_THRESHOLD_US,
        };
        let title = self.display_title();
        let artist = self.metadata.artist.clone().unwrap_or_default();
        let album = self.metadata.album.clone().unwrap_or_default();
        let has_video = self.metadata.has_video;
        let pos_us = self.session.position_us();
        let dur_us = self.session.duration_us().unwrap_or(0);

        if let Some(smtc) = self.smtc.as_mut() {
            if state == SmtcPlaybackState::Closed {
                smtc.clear();
            } else {
                smtc.sync_state(state, nav);
                smtc.sync_metadata(&SmtcMetadata {
                    title,
                    artist,
                    album,
                    has_video,
                });
                smtc.sync_timeline(
                    pos_us,
                    dur_us,
                    state == SmtcPlaybackState::Playing,
                    force_timeline,
                );
            }
        }
    }

    fn display_title(&self) -> String {
        if let Some(src) = self.session.source() {
            let fallback = src
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(self.strings().app_title);
            self.metadata.display_title(fallback).to_string()
        } else {
            self.strings().app_title.to_string()
        }
    }

    fn status_banner_text(&self) -> Option<String> {
        let s = self.strings();
        match self.session.state() {
            PlaybackState::Loading { .. } => Some(s.status_loading.to_string()),
            PlaybackState::Buffering { .. } => Some(s.status_buffering.to_string()),
            PlaybackState::Ended => Some(s.status_ended.to_string()),
            PlaybackState::Error(err) => Some(match err {
                MediaError::NotFound { .. } => s.error_not_found.to_string(),
                MediaError::UnsupportedFormat { .. } | MediaError::StreamLimitExceeded { .. } => {
                    s.error_unsupported_format.to_string()
                }
                MediaError::OpenFailed { .. } => s.error_open_failed.to_string(),
                MediaError::DecodeFailed { .. } | MediaError::SeekFailed { .. } => {
                    s.error_decode_failed.to_string()
                }
                MediaError::AudioDeviceUnavailable { .. } => s.error_audio_unavailable.to_string(),
                MediaError::InvalidPreferences { .. } => s.error_open_failed.to_string(),
            }),
            _ => self
                .status_notice
                .as_ref()
                .filter(|(_, exp)| Instant::now() < *exp)
                .map(|(text, _)| text.clone()),
        }
    }

    fn recompute_layout(&mut self, window: &MakoAppWindow) {
        self.layout = Layout::compute(LayoutInput {
            width: self.width,
            height: self.height,
            dpi_scale: self.dpi_scale,
            full_screen: window.is_full_screen(),
            has_media: self.session.state().has_loaded_media()
                || matches!(self.session.state(), PlaybackState::Loading { .. }),
            has_video: self.metadata.has_video,
            hud_alpha: self.motion.hud_alpha.value,
            playlist_progress: self.motion.playlist_slide.value,
            playlist_len: self.playlist.len(),
            playlist_scroll_px: self.playlist_scroll_px,
        });
    }

    fn update_animation_targets(&mut self, window: &mut MakoAppWindow) {
        let playing_video = self.metadata.has_video && self.session.state().is_active_rendering();
        let over_chrome = self.layout.is_over_chrome(
            self.last_pointer.0,
            self.last_pointer.1,
            self.playlist_open,
        );
        let hud_wanted = !playing_video
            || self.dragging.is_some()
            || self.playlist_open
            || over_chrome
            || self.last_pointer_activity.elapsed() < HUD_IDLE_HIDE_DELAY;

        self.motion
            .hud_alpha
            .set_target(if hud_wanted { 1.0 } else { 0.0 });
        self.motion.seek_knob.set_target(
            if self.hovered == Some(Control::SeekBar)
                || matches!(self.dragging, Some(DragTarget::SeekBar))
            {
                1.0
            } else {
                0.0
            },
        );
        self.motion.vol_knob.set_target(
            if self.hovered == Some(Control::VolumeSlider)
                || matches!(self.dragging, Some(DragTarget::Volume))
            {
                1.0
            } else {
                0.0
            },
        );
        self.motion
            .playlist_slide
            .set_target(if self.playlist_open { 1.0 } else { 0.0 });

        self.sleep_guard
            .set_inhibit(self.session.should_inhibit_display_sleep());

        let should_animate = self.session.state().is_active_rendering()
            || self.motion.is_moving()
            || self.chrome_anim.is_animating()
            || (playing_video && hud_wanted && !over_chrome && self.dragging.is_none());
        window.set_animating(should_animate);

        if playing_video && self.motion.hud_alpha.value < 0.05 && !over_chrome {
            window.show_cursor(WinCursor::Hidden);
        }
    }

    fn paint(&mut self, window: &mut MakoAppWindow) {
        self.recompute_layout(window);
        let w = self.width as usize;
        let h = self.height as usize;
        if w == 0 || h == 0 {
            return;
        }
        if self.pixels.len() != w * h {
            self.pixels.resize(w * h, 0);
        }

        let title = self.display_title();
        let chapter_caption = self
            .metadata
            .chapter_at(self.session.position_us())
            .map(|c| c.title.clone())
            .filter(|t| !t.is_empty());
        let scrub_chapter = self
            .scrub
            .hover_fraction()
            .and_then(|_| self.metadata.chapter_at(self.scrub.hover_pts_us()))
            .map(|c| c.title.clone())
            .filter(|t| !t.is_empty());
        let scrub_thumb = self.scrub.hover_bucket().and_then(|bucket| {
            self.thumb_worker.get_exact(bucket).or_else(|| {
                self.thumb_worker
                    .get_nearest(self.scrub.hover_pts_us(), 15_000_000)
            })
        });
        let playlist_titles: Vec<String> = self
            .playlist
            .items()
            .iter()
            .map(|item| item.display_name.clone())
            .collect();
        let status_banner = self.status_banner_text();

        let audio_artist_album = match (&self.metadata.artist, &self.metadata.album) {
            (Some(a), Some(b)) => Some(format!("{a} \u{00B7} {b}")),
            (Some(a), None) => Some(a.clone()),
            (None, Some(b)) => Some(b.clone()),
            (None, None) => None,
        };
        let audio_codec_badge = self.tracks.audio.first().map(|a| {
            format!(
                "{} \u{00B7} {} Hz \u{00B7} {}ch",
                a.codec.to_uppercase(),
                a.sample_rate,
                a.channels
            )
        });

        let strings = self.strings();
        let sub_vp = self.layout.subtitle_viewport();
        let sub_content = self.subtitles.resolve_at(
            self.session.position_us(),
            self.prefs.subtitle_delay_ms,
            sub_vp.width.max(1.0) as u32,
            sub_vp.height.max(1.0) as u32,
        );

        let view = MediaView {
            strings,
            tokens: &self.tokens,
            lights: &self.lights,
            title: &title,
            subtitle_caption: chapter_caption.as_deref(),
            state: self.session.state(),
            has_media: self.session.state().has_loaded_media()
                || matches!(self.session.state(), PlaybackState::Loading { .. }),
            has_video: self.metadata.has_video,
            position_us: self.session.position_us(),
            duration_us: self.session.duration_us(),
            volume: self.session.volume(),
            muted: self.session.is_muted(),
            speed: self.session.speed(),
            full_screen: window.is_full_screen(),
            subtitles_active: self.selection.subtitle.is_some(),
            repeat: self.playlist.repeat_mode(),
            shuffle: self.playlist.is_shuffle(),
            hud_alpha: self.motion.hud_alpha.value,
            seek_knob_scale: self.motion.seek_knob.value,
            vol_knob_scale: self.motion.vol_knob.value,
            playlist_progress: self.motion.playlist_slide.value,
            playlist_titles: &playlist_titles,
            playlist_current: self.playlist.current_index(),
            chapters: &self.metadata.chapters,
            hovered: self.hovered,
            pressed: self.pressed,
            focused: self.focused,
            scrub_hover_fraction: self.scrub.hover_fraction(),
            scrub_hover_pts_us: self.scrub.hover_pts_us(),
            scrub_chapter_title: scrub_chapter.as_deref(),
            scrub_thumbnail: scrub_thumb.as_ref(),
            status_banner: status_banner.as_deref(),
            audio_artist_album: audio_artist_album.as_deref(),
            audio_codec_badge: audio_codec_badge.as_deref(),
            subtitle_style: &self.subtitle_style,
            subtitle_content: &sub_content,
        };

        self.scene
            .paint(&mut self.pixels, w, h, &self.layout, &view);

        let full_rect = [ScreenRect::new(0, 0, self.width as i32, self.height as i32)];
        if window
            .present_rects(self.width, self.height, &self.pixels, &full_rect)
            .is_err()
        {
            self.present_failures = self.present_failures.saturating_add(1);
            if self.present_failures >= PRESENT_ATTEMPTS {
                self.present_failures = 0;
            }
        } else {
            self.present_failures = 0;
        }
        self.dirty = false;
    }

    fn activate_control(&mut self, window: &mut MakoAppWindow, ctrl: Control) {
        match ctrl {
            Control::OpenFile | Control::PlaylistAdd => self.spawn_file_picker(false),
            Control::PlaylistToggle => {
                self.playlist_open = !self.playlist_open;
                self.sync_presenter_bounds();
                self.dirty = true;
            }
            Control::TopSubtitlesMenu => {
                if let Some(entry) = self.layout.rect_of(ctrl) {
                    self.pending_menu = Some(PendingMenuKind::Subtitles {
                        anchor: (entry.rect.right(), entry.rect.bottom()),
                        placement: AnchorPlacement::BelowRight,
                    });
                }
            }
            Control::TopOptionsMenu => {
                if let Some(entry) = self.layout.rect_of(ctrl) {
                    self.pending_menu = Some(PendingMenuKind::Options {
                        anchor: (entry.rect.right(), entry.rect.bottom()),
                    });
                }
            }
            Control::PlayPause => self.dispatch_command(TransportCommand::TogglePlayPause),
            Control::Previous => self.play_previous_item(),
            Control::Next => self.play_next_item(),
            Control::StepBack => {
                self.dispatch_command(TransportCommand::StepFrame { forward: false });
            }
            Control::StepForward => {
                self.dispatch_command(TransportCommand::StepFrame { forward: true });
            }
            Control::Mute => self.dispatch_command(TransportCommand::ToggleMute),
            Control::SpeedMenu => {
                if let Some(entry) = self.layout.rect_of(ctrl) {
                    self.pending_menu = Some(PendingMenuKind::Speed {
                        anchor: (entry.rect.center_x(), entry.rect.y),
                    });
                }
            }
            Control::SubtitlesMenu => {
                if let Some(entry) = self.layout.rect_of(ctrl) {
                    self.pending_menu = Some(PendingMenuKind::Subtitles {
                        anchor: (entry.rect.center_x(), entry.rect.y),
                        placement: AnchorPlacement::Above,
                    });
                }
            }
            Control::Fullscreen => {
                let next = !window.is_full_screen();
                let _ = window.set_full_screen(next);
                self.dirty = true;
            }
            Control::PlaylistRepeat => {
                let next = self.playlist.repeat_mode().cycle();
                self.playlist.set_repeat_mode(next);
                self.persist_prefs();
                self.dirty = true;
            }
            Control::PlaylistShuffle => {
                let next = !self.playlist.is_shuffle();
                self.playlist.set_shuffle(next, unix_secs_now().max(1));
                self.persist_prefs();
                self.dirty = true;
            }
            Control::PlaylistRow(idx) => {
                if let Some(item) = self.playlist.select(idx) {
                    let path = item.source.clone();
                    self.dispatch_command(TransportCommand::Open {
                        path,
                        autoplay: true,
                    });
                }
            }
            Control::SeekBar | Control::VolumeSlider => {}
        }
    }

    fn build_menu_entries(&self, kind: PendingMenuKind, full_screen: bool) -> Vec<GlassMenuEntry> {
        let s = self.strings();
        let item = |id: u32, label: String, icon: GlassMenuIcon, checked: bool, enabled: bool| {
            GlassMenuEntry::Item {
                id,
                label,
                icon,
                shortcut_text: None,
                checked,
                destructive: false,
                enabled,
            }
        };

        let speed_items = || -> Vec<GlassMenuEntry> {
            PLAYBACK_SPEED_PRESETS
                .iter()
                .enumerate()
                .map(|(i, &spd)| {
                    let p = PlaybackSpeed::new(spd);
                    let label = if p.is_normal() {
                        s.speed_normal.to_string()
                    } else {
                        format_speed(p)
                    };
                    let checked = (self.session.speed().as_f32() - spd).abs() < 0.02;
                    item(
                        CMD_SPEED_BASE + i as u32,
                        label,
                        GlassMenuIcon::None,
                        checked,
                        true,
                    )
                })
                .collect()
        };

        let subtitle_items = || -> Vec<GlassMenuEntry> {
            let mut entries = vec![item(
                CMD_SUBTITLE_OFF,
                s.menu_subtitles_off.to_string(),
                GlassMenuIcon::None,
                self.selection.subtitle.is_none(),
                true,
            )];
            for (idx, tr) in self.tracks.subtitles.iter().enumerate() {
                let label = tr
                    .title
                    .clone()
                    .or_else(|| tr.language.clone())
                    .unwrap_or_else(|| fill(s.track_numbered, &[&(idx + 1)]));
                entries.push(item(
                    CMD_SUBTITLE_TRACK_BASE + idx as u32,
                    label,
                    GlassMenuIcon::None,
                    self.selection.subtitle == Some(tr.id),
                    true,
                ));
            }
            entries.push(GlassMenuEntry::Separator);
            entries.push(item(
                CMD_LOAD_SUBTITLE,
                s.menu_load_subtitle.to_string(),
                GlassMenuIcon::Open,
                false,
                self.session.state().has_loaded_media(),
            ));
            entries.push(GlassMenuEntry::Separator);
            entries.push(GlassMenuEntry::section(format!(
                "{} ({})",
                s.menu_subtitle_delay,
                fill(s.offset_ms_value, &[&self.prefs.subtitle_delay_ms])
            )));
            entries.push(item(
                CMD_SUB_DELAY_MINUS,
                fill(s.offset_ms_value, &[&-100]),
                GlassMenuIcon::None,
                false,
                true,
            ));
            entries.push(item(
                CMD_SUB_DELAY_PLUS,
                fill(s.offset_ms_value, &[&100]),
                GlassMenuIcon::None,
                false,
                true,
            ));
            entries.push(item(
                CMD_SUB_DELAY_RESET,
                s.offset_reset.to_string(),
                GlassMenuIcon::None,
                false,
                self.prefs.subtitle_delay_ms != 0,
            ));
            entries
        };

        let audio_items = || -> Vec<GlassMenuEntry> {
            self.tracks
                .audio
                .iter()
                .enumerate()
                .map(|(idx, tr)| {
                    let label = tr
                        .title
                        .clone()
                        .or_else(|| tr.language.clone())
                        .unwrap_or_else(|| fill(s.track_numbered, &[&(idx + 1)]));
                    item(
                        CMD_AUDIO_TRACK_BASE + idx as u32,
                        label,
                        GlassMenuIcon::None,
                        self.selection.audio == Some(tr.id),
                        true,
                    )
                })
                .collect()
        };

        let aspect_items = || -> Vec<GlassMenuEntry> {
            let modes = [
                (AspectRatioMode::Auto, s.aspect_auto),
                (AspectRatioMode::Fill, s.aspect_fill),
                (AspectRatioMode::Stretch, s.aspect_stretch),
                (AspectRatioMode::Ratio16x9, s.aspect_16_9),
                (AspectRatioMode::Ratio4x3, s.aspect_4_3),
                (AspectRatioMode::Ratio21x9, s.aspect_21_9),
            ];
            modes
                .iter()
                .enumerate()
                .map(|(i, &(m, label))| {
                    item(
                        CMD_ASPECT_BASE + i as u32,
                        label.to_string(),
                        GlassMenuIcon::None,
                        self.prefs.aspect_ratio == m,
                        true,
                    )
                })
                .collect()
        };

        let chapter_items = || -> Vec<GlassMenuEntry> {
            let cur_pos = self.session.position_us();
            self.metadata
                .chapters
                .iter()
                .enumerate()
                .map(|(i, ch)| {
                    let label = if ch.title.trim().is_empty() {
                        fill(s.chapter_numbered, &[&(i + 1)])
                    } else {
                        ch.title.clone()
                    };
                    item(
                        CMD_CHAPTER_BASE + i as u32,
                        label,
                        GlassMenuIcon::None,
                        ch.contains(cur_pos),
                        true,
                    )
                })
                .collect()
        };

        let repeat_items = || -> Vec<GlassMenuEntry> {
            vec![
                item(
                    CMD_REPEAT_OFF,
                    s.repeat_off.to_string(),
                    GlassMenuIcon::None,
                    self.playlist.repeat_mode() == RepeatMode::Off,
                    true,
                ),
                item(
                    CMD_REPEAT_ALL,
                    s.repeat_all.to_string(),
                    GlassMenuIcon::None,
                    self.playlist.repeat_mode() == RepeatMode::All,
                    true,
                ),
                item(
                    CMD_REPEAT_ONE,
                    s.repeat_one.to_string(),
                    GlassMenuIcon::None,
                    self.playlist.repeat_mode() == RepeatMode::One,
                    true,
                ),
            ]
        };

        let av_offset_items = || -> Vec<GlassMenuEntry> {
            vec![
                GlassMenuEntry::section(fill(s.offset_ms_value, &[&self.session.av_offset_ms()])),
                item(
                    CMD_AV_OFFSET_MINUS,
                    fill(s.offset_ms_value, &[&-50]),
                    GlassMenuIcon::None,
                    false,
                    true,
                ),
                item(
                    CMD_AV_OFFSET_PLUS,
                    fill(s.offset_ms_value, &[&50]),
                    GlassMenuIcon::None,
                    false,
                    true,
                ),
                item(
                    CMD_AV_OFFSET_RESET,
                    s.offset_reset.to_string(),
                    GlassMenuIcon::None,
                    false,
                    self.session.av_offset_ms() != 0,
                ),
            ]
        };

        match kind {
            PendingMenuKind::Speed { .. } => speed_items(),
            PendingMenuKind::Subtitles { .. } => subtitle_items(),
            PendingMenuKind::Options { .. } | PendingMenuKind::Context { .. } => {
                let mut entries = Vec::new();
                if matches!(kind, PendingMenuKind::Context { .. })
                    && self.session.state().has_loaded_media()
                {
                    let play_label = if matches!(self.session.state(), PlaybackState::Playing) {
                        s.pause
                    } else {
                        s.play
                    };
                    entries.push(item(
                        CMD_PLAY_PAUSE,
                        play_label.to_string(),
                        GlassMenuIcon::None,
                        false,
                        true,
                    ));
                    entries.push(item(
                        CMD_STOP,
                        s.stop.to_string(),
                        GlassMenuIcon::None,
                        false,
                        true,
                    ));
                    if self.metadata.has_video {
                        entries.push(item(
                            CMD_STEP_FWD,
                            s.step_frame_forward.to_string(),
                            GlassMenuIcon::None,
                            false,
                            true,
                        ));
                        entries.push(item(
                            CMD_STEP_BACK,
                            s.step_frame_backward.to_string(),
                            GlassMenuIcon::None,
                            false,
                            true,
                        ));
                    }
                    entries.push(GlassMenuEntry::Separator);
                }

                entries.push(item(
                    CMD_OPEN_FILE,
                    s.open_file.to_string(),
                    GlassMenuIcon::Open,
                    false,
                    true,
                ));
                entries.push(item(
                    CMD_LOAD_SUBTITLE,
                    s.open_subtitle.to_string(),
                    GlassMenuIcon::File,
                    false,
                    self.session.state().has_loaded_media(),
                ));
                entries.push(GlassMenuEntry::Separator);

                let audio = audio_items();
                if !audio.is_empty() {
                    entries.push(GlassMenuEntry::Submenu {
                        label: s.menu_audio_track.to_string(),
                        icon: GlassMenuIcon::None,
                        items: audio,
                    });
                }
                entries.push(GlassMenuEntry::Submenu {
                    label: s.menu_subtitle_track.to_string(),
                    icon: GlassMenuIcon::None,
                    items: subtitle_items(),
                });
                entries.push(GlassMenuEntry::Submenu {
                    label: s.menu_speed.to_string(),
                    icon: GlassMenuIcon::None,
                    items: speed_items(),
                });
                if self.metadata.has_video {
                    entries.push(GlassMenuEntry::Submenu {
                        label: s.menu_aspect_ratio.to_string(),
                        icon: GlassMenuIcon::None,
                        items: aspect_items(),
                    });
                }
                let chapters = chapter_items();
                if !chapters.is_empty() {
                    entries.push(GlassMenuEntry::Submenu {
                        label: s.menu_chapters.to_string(),
                        icon: GlassMenuIcon::None,
                        items: chapters,
                    });
                }
                entries.push(GlassMenuEntry::Submenu {
                    label: s.menu_av_offset.to_string(),
                    icon: GlassMenuIcon::None,
                    items: av_offset_items(),
                });
                entries.push(GlassMenuEntry::Separator);
                entries.push(GlassMenuEntry::Submenu {
                    label: s.menu_repeat.to_string(),
                    icon: GlassMenuIcon::None,
                    items: repeat_items(),
                });
                entries.push(item(
                    CMD_TOGGLE_SHUFFLE,
                    s.menu_shuffle.to_string(),
                    GlassMenuIcon::None,
                    self.playlist.is_shuffle(),
                    true,
                ));
                entries.push(item(
                    CMD_TOGGLE_PLAYLIST,
                    s.menu_playlist.to_string(),
                    GlassMenuIcon::ViewList,
                    self.playlist_open,
                    true,
                ));
                entries.push(GlassMenuEntry::Separator);
                entries.push(item(
                    CMD_TOGGLE_HW_DECODE,
                    s.menu_hardware_decode.to_string(),
                    GlassMenuIcon::Settings,
                    self.prefs.hardware_decode,
                    true,
                ));
                entries.push(item(
                    CMD_FULLSCREEN,
                    if full_screen {
                        s.exit_fullscreen.to_string()
                    } else {
                        s.fullscreen.to_string()
                    },
                    GlassMenuIcon::Maximize,
                    full_screen,
                    true,
                ));
                entries
            }
        }
    }

    fn apply_menu_command(&mut self, window: &mut MakoAppWindow, id: u32) {
        match id {
            CMD_PLAY_PAUSE => self.dispatch_command(TransportCommand::TogglePlayPause),
            CMD_STOP => self.dispatch_command(TransportCommand::Stop),
            CMD_OPEN_FILE => self.spawn_file_picker(false),
            CMD_LOAD_SUBTITLE => self.spawn_file_picker(true),
            CMD_STEP_FWD => self.dispatch_command(TransportCommand::StepFrame { forward: true }),
            CMD_STEP_BACK => self.dispatch_command(TransportCommand::StepFrame { forward: false }),
            CMD_FULLSCREEN => {
                let next = !window.is_full_screen();
                let _ = window.set_full_screen(next);
            }
            CMD_TOGGLE_PLAYLIST => {
                self.playlist_open = !self.playlist_open;
                self.sync_presenter_bounds();
            }
            CMD_TOGGLE_SHUFFLE => {
                let next = !self.playlist.is_shuffle();
                self.playlist.set_shuffle(next, unix_secs_now().max(1));
                self.persist_prefs();
            }
            CMD_TOGGLE_HW_DECODE => {
                self.prefs.hardware_decode = !self.prefs.hardware_decode;
                self.persist_prefs();
            }
            CMD_REPEAT_OFF => {
                self.playlist.set_repeat_mode(RepeatMode::Off);
                self.persist_prefs();
            }
            CMD_REPEAT_ALL => {
                self.playlist.set_repeat_mode(RepeatMode::All);
                self.persist_prefs();
            }
            CMD_REPEAT_ONE => {
                self.playlist.set_repeat_mode(RepeatMode::One);
                self.persist_prefs();
            }
            CMD_AV_OFFSET_MINUS => {
                let next = self.session.av_offset_ms() - 50;
                self.dispatch_command(TransportCommand::SetAvOffsetMs(next));
                self.persist_prefs();
            }
            CMD_AV_OFFSET_PLUS => {
                let next = self.session.av_offset_ms() + 50;
                self.dispatch_command(TransportCommand::SetAvOffsetMs(next));
                self.persist_prefs();
            }
            CMD_AV_OFFSET_RESET => {
                self.dispatch_command(TransportCommand::SetAvOffsetMs(0));
                self.persist_prefs();
            }
            CMD_SUB_DELAY_MINUS => {
                self.prefs.subtitle_delay_ms = (self.prefs.subtitle_delay_ms - 100).clamp(
                    media_core::MIN_SUBTITLE_DELAY_MS,
                    media_core::MAX_SUBTITLE_DELAY_MS,
                );
                self.persist_prefs();
            }
            CMD_SUB_DELAY_PLUS => {
                self.prefs.subtitle_delay_ms = (self.prefs.subtitle_delay_ms + 100).clamp(
                    media_core::MIN_SUBTITLE_DELAY_MS,
                    media_core::MAX_SUBTITLE_DELAY_MS,
                );
                self.persist_prefs();
            }
            CMD_SUB_DELAY_RESET => {
                self.prefs.subtitle_delay_ms = 0;
                self.persist_prefs();
            }
            CMD_SUBTITLE_OFF => self.select_subtitle_by_id(None),
            n if (CMD_ASPECT_BASE..CMD_ASPECT_BASE + 6).contains(&n) => {
                let modes = [
                    AspectRatioMode::Auto,
                    AspectRatioMode::Fill,
                    AspectRatioMode::Stretch,
                    AspectRatioMode::Ratio16x9,
                    AspectRatioMode::Ratio4x3,
                    AspectRatioMode::Ratio21x9,
                ];
                let mode = modes[(n - CMD_ASPECT_BASE) as usize];
                self.prefs.aspect_ratio = mode;
                if let Some(p) = self.presenter.as_mut() {
                    p.set_aspect_mode(mode);
                    if let Some(frame) = &self.last_video_frame
                        && let Some(surf) = frame.as_surface()
                    {
                        let _ = p.present_frame(&surf, frame.meta.color, 0);
                    }
                }
                self.persist_prefs();
            }
            n if (CMD_SPEED_BASE..CMD_SPEED_BASE + PLAYBACK_SPEED_PRESETS.len() as u32)
                .contains(&n) =>
            {
                let spd = PLAYBACK_SPEED_PRESETS[(n - CMD_SPEED_BASE) as usize];
                self.dispatch_command(TransportCommand::SetSpeed(spd));
                self.persist_prefs();
            }
            n if (CMD_AUDIO_TRACK_BASE..CMD_SUBTITLE_TRACK_BASE).contains(&n) => {
                let idx = (n - CMD_AUDIO_TRACK_BASE) as usize;
                if let Some(tr) = self.tracks.audio.get(idx) {
                    self.select_audio_by_id(Some(tr.id));
                }
            }
            n if (CMD_SUBTITLE_TRACK_BASE..CMD_CHAPTER_BASE).contains(&n) => {
                let idx = (n - CMD_SUBTITLE_TRACK_BASE) as usize;
                if let Some(tr) = self.tracks.subtitles.get(idx) {
                    self.select_subtitle_by_id(Some(tr.id));
                }
            }
            n if n >= CMD_CHAPTER_BASE => {
                let idx = (n - CMD_CHAPTER_BASE) as usize;
                if let Some(ch) = self.metadata.chapters.get(idx) {
                    self.dispatch_command(TransportCommand::Seek(SeekTarget::AbsoluteUs(
                        ch.start_us,
                    )));
                }
            }
            _ => {}
        }
        self.dirty = true;
    }

    fn handle_key(&mut self, window: &mut MakoAppWindow, key: u16, mods: WinModifiers) {
        self.last_pointer_activity = Instant::now();
        // Keep system shortcuts intact (Alt+F4, Alt+Space).
        if mods.alt {
            return;
        }
        match key {
            vk::TAB => {
                let order = self.layout.focusable_controls();
                if order.is_empty() {
                    self.focused = None;
                } else {
                    let next = match self
                        .focused
                        .and_then(|cur| order.iter().position(|&c| c == cur))
                    {
                        None => {
                            if mods.shift {
                                *order.last().unwrap()
                            } else {
                                order[0]
                            }
                        }
                        Some(idx) => {
                            if mods.shift {
                                order[(idx + order.len() - 1) % order.len()]
                            } else {
                                order[(idx + 1) % order.len()]
                            }
                        }
                    };
                    self.focused = Some(next);
                }
                self.dirty = true;
            }
            VK_RETURN => {
                if let Some(ctrl) = self.focused {
                    self.activate_control(window, ctrl);
                } else if !self.session.state().has_loaded_media() {
                    self.spawn_file_picker(false);
                }
            }
            vk::SPACE => {
                if let Some(ctrl) = self.focused
                    && !matches!(ctrl, Control::SeekBar | Control::VolumeSlider)
                {
                    self.activate_control(window, ctrl);
                } else {
                    self.dispatch_command(TransportCommand::TogglePlayPause);
                }
            }
            VK_K => self.dispatch_command(TransportCommand::TogglePlayPause),
            VK_J => {
                self.dispatch_command(TransportCommand::Seek(SeekTarget::RelativeUs(-10_000_000)));
            }
            VK_L => {
                self.dispatch_command(TransportCommand::Seek(SeekTarget::RelativeUs(10_000_000)));
            }
            vk::LEFT => {
                if mods.ctrl {
                    if let Some(ch) = self.metadata.previous_chapter(self.session.position_us()) {
                        self.dispatch_command(TransportCommand::Seek(SeekTarget::AbsoluteUs(
                            ch.start_us,
                        )));
                    }
                } else {
                    let step = if mods.shift { -30_000_000 } else { -5_000_000 };
                    self.dispatch_command(TransportCommand::Seek(SeekTarget::RelativeUs(step)));
                }
            }
            vk::RIGHT => {
                if mods.ctrl {
                    if let Some(ch) = self.metadata.next_chapter(self.session.position_us()) {
                        self.dispatch_command(TransportCommand::Seek(SeekTarget::AbsoluteUs(
                            ch.start_us,
                        )));
                    }
                } else {
                    let step = if mods.shift { 30_000_000 } else { 5_000_000 };
                    self.dispatch_command(TransportCommand::Seek(SeekTarget::RelativeUs(step)));
                }
            }
            VK_OEM_COMMA => {
                self.dispatch_command(TransportCommand::StepFrame { forward: false });
            }
            VK_OEM_PERIOD => {
                self.dispatch_command(TransportCommand::StepFrame { forward: true });
            }
            vk::UP => {
                let next = self.session.volume().step_up().as_f32();
                self.dispatch_command(TransportCommand::SetVolume(next));
            }
            vk::DOWN => {
                let next = self.session.volume().step_down().as_f32();
                self.dispatch_command(TransportCommand::SetVolume(next));
            }
            VK_M => self.dispatch_command(TransportCommand::ToggleMute),
            VK_F | vk::F11 => {
                let next = !window.is_full_screen();
                let _ = window.set_full_screen(next);
                self.dirty = true;
            }
            VK_OEM_4 => {
                let next = self.session.speed().step_down().as_f32();
                self.dispatch_command(TransportCommand::SetSpeed(next));
            }
            VK_OEM_6 => {
                let next = self.session.speed().step_up().as_f32();
                self.dispatch_command(TransportCommand::SetSpeed(next));
            }
            VK_BACK => {
                self.dispatch_command(TransportCommand::SetSpeed(1.0));
            }
            VK_C => {
                if self.selection.subtitle.is_some() {
                    self.select_subtitle_by_id(None);
                } else if let Some(first) = self.tracks.subtitles.first() {
                    self.select_subtitle_by_id(Some(first.id));
                }
            }
            VK_P => {
                self.playlist_open = !self.playlist_open;
                self.sync_presenter_bounds();
                self.dirty = true;
            }
            VK_O if mods.ctrl => self.spawn_file_picker(false),
            vk::ESCAPE => {
                if window.is_full_screen() {
                    let _ = window.set_full_screen(false);
                    self.dirty = true;
                } else if self.playlist_open {
                    self.playlist_open = false;
                    self.sync_presenter_bounds();
                    self.dirty = true;
                } else if self.focused.is_some() {
                    self.focused = None;
                    self.dirty = true;
                }
            }
            _ => {}
        }
    }

    fn shutdown(&mut self) {
        self.persist_prefs();
        self.sleep_guard.set_inhibit(false);
        self.backend.close();
        self.audio_sink.shutdown();
        self.thumb_worker.close();
        if let Some(smtc) = self.smtc.as_mut() {
            smtc.clear();
        }
        if let Some(p) = self.presenter.as_mut() {
            p.detach_from_window();
        }
    }
}

impl AppWindowHandler for MediaApp {
    fn chrome_hit_test(&self, local_x: f32, local_y: f32) -> ChromeHitTarget {
        if self.layout.hit_test(local_x, local_y).is_some() {
            return ChromeHitTarget::Client;
        }
        let tl = self
            .layout
            .chrome
            .traffic_lights
            .hit_button(local_x, local_y);
        let is_drag = self.layout.top_bar.contains(local_x, local_y) && tl.is_none();
        standard_chrome_hit_test(
            self.layout.width,
            self.layout.height,
            self.layout.scale,
            true,
            self.lights.state.maximized,
            local_x,
            local_y,
            tl,
            is_drag,
        )
    }

    fn cursor_shape(&self) -> WinCursor {
        if self.metadata.has_video
            && self.session.state().is_active_rendering()
            && self.motion.hud_alpha.value < 0.05
            && !self.layout.is_over_chrome(
                self.last_pointer.0,
                self.last_pointer.1,
                self.playlist_open,
            )
        {
            WinCursor::Hidden
        } else {
            WinCursor::Arrow
        }
    }

    fn on_event(&mut self, window: &mut MakoAppWindow, event: AppWindowEvent) {
        // Apply any result returned by a deferred GlassMenu modal task.
        let modal_cmd = self.pending_modal_cmd.borrow_mut().take();
        if let Some(cmd) = modal_cmd {
            self.apply_menu_command(window, cmd);
        }

        match event {
            AppWindowEvent::MouseMove { x, y, .. } => {
                self.last_pointer = (x, y);
                self.last_pointer_activity = Instant::now();
                let chrome_changed =
                    self.lights
                        .state
                        .on_pointer_move(&self.layout.chrome.traffic_lights, x, y);
                if chrome_changed {
                    self.chrome_anim.sync_targets(&self.lights.state);
                    self.dirty = true;
                }

                if let Some(drag) = self.dragging {
                    match drag {
                        DragTarget::SeekBar => {
                            let frac = self.layout.seek_fraction_at(x);
                            let dur = self.session.duration_us().unwrap_or(0);
                            if let ScrubAction::CommitDragSeek { target_pts_us } =
                                self.scrub.on_drag_move(frac, dur, self.mono_us())
                            {
                                self.dispatch_command(TransportCommand::Seek(
                                    SeekTarget::AbsoluteUs(target_pts_us),
                                ));
                            }
                            self.dirty = true;
                        }
                        DragTarget::Volume => {
                            let vol = self.layout.volume_at(x);
                            self.dispatch_command(TransportCommand::SetVolume(vol));
                        }
                    }
                } else {
                    let next_hover = self.layout.hit_test(x, y);
                    if next_hover != self.hovered {
                        self.hovered = next_hover;
                        self.dirty = true;
                    }
                    if next_hover == Some(Control::SeekBar)
                        && let Some(dur) = self.session.duration_us()
                    {
                        let frac = self.layout.seek_fraction_at(x);
                        let now_us = self.mono_us();
                        let action = self
                            .thumb_worker
                            .with_cache(|cache| self.scrub.on_hover_move(frac, dur, now_us, cache));
                        if let ScrubAction::DecodeThumbnail(req) = action {
                            self.thumb_worker.request(req);
                        }
                        self.dirty = true;
                    } else if self.scrub.is_visible() {
                        self.scrub.on_hover_leave();
                        self.thumb_worker.cancel_pending();
                        self.dirty = true;
                    }
                }
            }
            AppWindowEvent::MouseLeave => {
                if self.lights.state.on_pointer_leave() {
                    self.chrome_anim.sync_targets(&self.lights.state);
                    self.dirty = true;
                }
                if self.dragging.is_none() {
                    if self.hovered.take().is_some() {
                        self.dirty = true;
                    }
                    if self.scrub.is_visible() {
                        self.scrub.on_hover_leave();
                        self.thumb_worker.cancel_pending();
                        self.dirty = true;
                    }
                }
            }
            AppWindowEvent::CaptureLost => {
                if self.dragging.take().is_some() {
                    let _ = self.scrub.on_drag_end(false);
                    self.dirty = true;
                }
                self.pressed = None;
            }
            AppWindowEvent::MouseDown { x, y, button, .. } => {
                self.last_pointer = (x, y);
                self.last_pointer_activity = Instant::now();
                if button == 1 {
                    // Right-click anywhere opens Mako's native Liquid Glass context menu.
                    self.pending_menu = Some(PendingMenuKind::Context { anchor: (x, y) });
                    return;
                }
                if button != 0 {
                    return;
                }
                if self
                    .lights
                    .state
                    .on_pointer_down(&self.layout.chrome.traffic_lights, x, y)
                {
                    self.chrome_anim.sync_targets(&self.lights.state);
                    self.dirty = true;
                    return;
                }
                if let Some(ctrl) = self.layout.hit_test(x, y) {
                    self.pressed = Some(ctrl);
                    self.focused = Some(ctrl);
                    match ctrl {
                        Control::SeekBar => {
                            self.dragging = Some(DragTarget::SeekBar);
                            window.capture_pointer();
                            let frac = self.layout.seek_fraction_at(x);
                            let dur = self.session.duration_us().unwrap_or(0);
                            if let ScrubAction::CommitDragSeek { target_pts_us } =
                                self.scrub.on_drag_move(frac, dur, self.mono_us())
                            {
                                self.dispatch_command(TransportCommand::Seek(
                                    SeekTarget::AbsoluteUs(target_pts_us),
                                ));
                            }
                        }
                        Control::VolumeSlider => {
                            self.dragging = Some(DragTarget::Volume);
                            window.capture_pointer();
                            let vol = self.layout.volume_at(x);
                            self.dispatch_command(TransportCommand::SetVolume(vol));
                        }
                        _ => {}
                    }
                    self.dirty = true;
                } else {
                    self.focused = None;
                }
            }
            AppWindowEvent::MouseUp { x, y, button, .. } => {
                if button != 0 {
                    return;
                }
                let up = self
                    .lights
                    .state
                    .on_pointer_up(&self.layout.chrome.traffic_lights, x, y);
                if up.dirty || up.action.is_some() {
                    self.chrome_anim.sync_targets(&self.lights.state);
                    self.dirty = true;
                }
                if let Some(action) = up.action {
                    match action {
                        ChromeAction::Close => {
                            self.closing = true;
                            window.request_close();
                        }
                        ChromeAction::Minimize => window.minimize(),
                        ChromeAction::ToggleMaximize => window.toggle_maximize(),
                    }
                    return;
                }
                if let Some(drag) = self.dragging.take() {
                    window.release_pointer();
                    if matches!(drag, DragTarget::SeekBar) {
                        let keep_hover = self.layout.seek_hit.contains(x, y);
                        if let Some(final_pts) = self.scrub.on_drag_end(keep_hover) {
                            self.dispatch_command(TransportCommand::Seek(SeekTarget::AbsoluteUs(
                                final_pts,
                            )));
                        }
                    } else {
                        self.persist_prefs();
                    }
                    self.pressed = None;
                    self.dirty = true;
                    return;
                }
                if let Some(pressed) = self.pressed.take() {
                    if self.layout.hit_test(x, y) == Some(pressed) {
                        self.activate_control(window, pressed);
                    }
                    self.dirty = true;
                }
            }
            AppWindowEvent::DoubleClick { x, y, .. } => {
                if self.layout.hit_test(x, y).is_none() && self.layout.stage_rect.contains(x, y) {
                    let next = !window.is_full_screen();
                    let _ = window.set_full_screen(next);
                    self.dirty = true;
                }
            }
            AppWindowEvent::Wheel { x, y, delta_y, .. } => {
                if self.dragging.is_some() {
                    return;
                }
                if self.playlist_open && self.layout.playlist_list_rect.contains(x, y) {
                    let content_h =
                        self.playlist.len() as f32 * (PLAYLIST_ROW_H_DIP * self.dpi_scale).round();
                    let max_scroll = (content_h - self.layout.playlist_list_rect.height).max(0.0);
                    self.playlist_scroll_px =
                        (self.playlist_scroll_px - delta_y * 40.0).clamp(0.0, max_scroll);
                    self.dirty = true;
                } else {
                    let next = if delta_y > 0.0 {
                        self.session.volume().step_up().as_f32()
                    } else {
                        self.session.volume().step_down().as_f32()
                    };
                    self.dispatch_command(TransportCommand::SetVolume(next));
                }
            }
            AppWindowEvent::KeyDown { vk: key, mods } => self.handle_key(window, key, mods),
            AppWindowEvent::Resized {
                width,
                height,
                dpi_scale,
                maximized,
            } => {
                self.width = width.max(1);
                self.height = height.max(1);
                self.dpi_scale = dpi_scale.clamp(1.0, 3.0);
                if self.lights.state.on_maximized_changed(maximized) {
                    self.chrome_anim.sync_targets(&self.lights.state);
                }
                self.recompute_layout(window);
                self.sync_presenter_bounds();
                self.scene.invalidate_subtitles();
                self.dirty = true;
            }
            AppWindowEvent::FocusChanged(focused) => {
                if self.lights.state.on_focus_changed(focused) {
                    self.chrome_anim.sync_targets(&self.lights.state);
                    self.dirty = true;
                }
                if !focused && self.dragging.take().is_some() {
                    window.release_pointer();
                    let _ = self.scrub.on_drag_end(false);
                    self.dirty = true;
                }
            }
            AppWindowEvent::SystemThemeChanged(dark) => {
                self.os_dark = dark;
                let resolved = self.appearance.interface.dark(dark);
                self.tokens = ThemeTokens::from_appearance(&self.appearance, dark);
                window.set_dark_mode(resolved);
                self.dirty = true;
            }
            AppWindowEvent::SystemMotionChanged(reduced) => {
                self.os_reduced_motion = reduced;
            }
            AppWindowEvent::WallpaperChanged => {
                if let Some(cap) = self.menu_capture.as_mut() {
                    refresh_menu_capture_wallpaper(cap);
                }
            }
            AppWindowEvent::ExternalDrop(paths) => {
                self.open_paths(&paths, false);
                window.focus_and_restore();
            }
            AppWindowEvent::WorkerWake => {
                self.drain_async_channels(window);
                self.present_pending_video_frames(false);
                self.dirty = true;
            }
            AppWindowEvent::AnimationTick => {
                let now = Instant::now();
                let dt = now.saturating_duration_since(self.last_tick).as_secs_f32();
                self.last_tick = now;

                self.drain_async_channels(window);
                self.present_pending_video_frames(false);

                // Poll debounced scrub hover thumbnail dispatch.
                if let Some(dur) = self.session.duration_us() {
                    let now_us = self.mono_us();
                    let action = self
                        .thumb_worker
                        .with_cache(|cache| self.scrub.poll_debounce(dur, now_us, cache));
                    if let ScrubAction::DecodeThumbnail(req) = action {
                        self.thumb_worker.request(req);
                    }
                }

                let pref = self.motion_pref();
                let prev_drawer = self.motion.playlist_slide.value;
                if self.motion.step(dt, pref) {
                    self.dirty = true;
                    if (self.motion.playlist_slide.value - prev_drawer).abs() > 0.002 {
                        self.recompute_layout(window);
                        self.sync_presenter_bounds();
                    }
                }
                if self.chrome_anim.is_animating() {
                    self.chrome_anim.step(dt);
                    self.lights.anim = self.chrome_anim.snapshot();
                    self.dirty = true;
                }
                if self.session.state().is_active_rendering() {
                    self.dirty = true;
                }
            }
            AppWindowEvent::PaintRequested => {
                self.dirty = true;
            }
            AppWindowEvent::CloseRequested => {
                self.closing = true;
                self.persist_prefs();
                window.request_close();
            }
            AppWindowEvent::KeyUp { .. }
            | AppWindowEvent::Char(_)
            | AppWindowEvent::Minimized
            | AppWindowEvent::MoveFinished
            | AppWindowEvent::SmokeTimeout => {}
        }

        self.sync_smtc(false);
        self.update_animation_targets(window);
        if self.dirty {
            self.paint(window);
        }
    }

    fn take_deferred_modal(&mut self, window: &mut MakoAppWindow) -> Option<ModalTask> {
        let kind = self.pending_menu.take()?;
        let (local_anchor, placement) = match kind {
            PendingMenuKind::Context { anchor } => (anchor, AnchorPlacement::Cursor),
            PendingMenuKind::Subtitles { anchor, placement } => (anchor, placement),
            PendingMenuKind::Speed { anchor } => (anchor, AnchorPlacement::Above),
            PendingMenuKind::Options { anchor } => (anchor, AnchorPlacement::BelowRight),
        };
        let screen_anchor = window.client_to_screen(local_anchor.0, local_anchor.1);
        let monitor_rect = window.monitor_rect();
        let dpi_scale = self.dpi_scale;
        let entries = self.build_menu_entries(kind, window.is_full_screen());
        let theme = if self.tokens.dark
            || (self.metadata.has_video && self.session.state().has_loaded_media())
        {
            DockTheme::dark()
        } else {
            DockTheme::light()
        };
        let dcomp_ctx = window.ensure_dcomp_ctx();
        let capture = self.menu_capture.as_ref().and_then(wait_for_menu_capture);
        let out_slot = Rc::clone(&self.pending_modal_cmd);
        let wake = self.wake_handle;

        Some(Box::new(move || {
            let backdrop = GlassBackdropContext {
                dcomp_ctx: dcomp_ctx.as_deref(),
                capture_source: capture.as_ref(),
                host_backdrop: None,
                liquid_droplet: false,
                dock_material: false,
                hands_back_foreground: false,
                instant_open: false,
            };
            let chosen = show_glass_menu(
                screen_anchor,
                monitor_rect,
                placement,
                &theme,
                dpi_scale,
                &entries,
                backdrop,
            );
            if let Some(cmd) = chosen {
                *out_slot.borrow_mut() = Some(cmd);
                wake.wake();
            }
            None
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_motion_springs_settle_to_zero_idle_cost_in_both_full_and_reduced_motion() {
        let mut motion = MediaMotion::new();
        assert!(!motion.is_moving());

        motion.hud_alpha.set_target(0.0);
        motion.seek_knob.set_target(1.0);
        motion.vol_knob.set_target(1.0);
        motion.playlist_slide.set_target(1.0);
        assert!(motion.is_moving());

        // Step at 120 Hz for at most 1.5 seconds -> every spring MUST settle cleanly (0% GPU idle).
        let mut frames = 0usize;
        while motion.is_moving() && frames < 180 {
            motion.step(1.0 / 120.0, MotionPreference::Full);
            frames += 1;
        }
        assert!(
            !motion.is_moving(),
            "all media UI springs must settle within 1.5s to guarantee 0% GPU at idle"
        );
        assert_eq!(motion.hud_alpha.value, 0.0);
        assert_eq!(motion.seek_knob.value, 1.0);
        assert_eq!(motion.playlist_slide.value, 1.0);

        // Under Reduced Motion, every spring settles on the very first step.
        motion.hud_alpha.set_target(1.0);
        motion.playlist_slide.set_target(0.0);
        assert!(motion.step(1.0 / 60.0, MotionPreference::Reduced));
        assert!(!motion.is_moving());
        assert_eq!(motion.hud_alpha.value, 1.0);
        assert_eq!(motion.playlist_slide.value, 0.0);
    }
}
