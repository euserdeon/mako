#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Interactive Tidal Glass demo host using `winit` + `softbuffer` (zero heavy UI/GPU stack).
//! Supports live video/image drag-and-drop, `[U]` native file picker, and split BG/Glass profiling.

use std::num::NonZeroU32;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use softbuffer::{Context, Surface};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

use tidal_glass::controls::{ControlAction, ControlState, FrameMetrics};
use tidal_glass::demo_background::{BackgroundPreset, DemoBackground};
use tidal_glass::math::Vec2;
use tidal_glass::tidal_glass::TidalGlass;
use tidal_glass::video_backdrop::{VideoBackdrop, spawn_media_file_picker};

const INITIAL_W: u32 = 960;
const INITIAL_H: u32 = 540;
const TARGET_FRAME: Duration = Duration::from_micros(16_667);

type PickerSlot = Arc<Mutex<Option<Option<PathBuf>>>>;

struct App {
    window: Option<Rc<Window>>,
    surface: Option<Surface<Rc<Window>, Rc<Window>>>,
    bg_buf: Vec<u32>,
    bg_renderer: DemoBackground,
    glass: TidalGlass,
    controls: ControlState,
    video: Option<VideoBackdrop>,
    use_video: bool,
    pending_path: Option<PathBuf>,
    file_picker: Option<PickerSlot>,
    status_msg: Option<(String, Instant)>,
    dragging_main: bool,
    last_frame: Instant,
    sim_time: f32,
    smooth_bg_ms: f32,
    smooth_glass_ms: f32,
    smooth_frame_ms: f32,
    width: usize,
    height: usize,
    surface_size: (usize, usize),
}

impl App {
    fn new(initial_media: Option<PathBuf>) -> Self {
        let controls = ControlState::new(INITIAL_W as f32, INITIAL_H as f32);
        let glass = TidalGlass::new(controls.target_params);
        let bg_renderer = DemoBackground::new(controls.bg_preset);
        Self {
            window: None,
            surface: None,
            bg_buf: vec![0; (INITIAL_W * INITIAL_H) as usize],
            bg_renderer,
            glass,
            controls,
            video: None,
            use_video: false,
            pending_path: initial_media,
            file_picker: None,
            status_msg: None,
            dragging_main: false,
            last_frame: Instant::now(),
            sim_time: 0.0,
            smooth_bg_ms: 0.0,
            smooth_glass_ms: 0.0,
            smooth_frame_ms: 0.0,
            width: INITIAL_W as usize,
            height: INITIAL_H as usize,
            surface_size: (0, 0),
        }
    }

    fn set_status(&mut self, msg: impl Into<String>) {
        self.status_msg = Some((msg.into(), Instant::now() + Duration::from_secs(5)));
    }

    fn load_media(&mut self, path: PathBuf) {
        let (w, h) = (self.width.max(16), self.height.max(16));
        match VideoBackdrop::open(path, w, h) {
            Ok(backdrop) => {
                let name = backdrop.display_name().to_string();
                self.video = Some(backdrop);
                self.use_video = true;
                self.set_status(format!("LOADED {name}"));
            }
            Err(err) => {
                self.set_status(err);
            }
        }
    }

    fn poll_file_picker(&mut self) {
        let picked = if let Some(slot) = &self.file_picker {
            if let Ok(mut guard) = slot.try_lock() {
                guard.take()
            } else {
                None
            }
        } else {
            None
        };
        if let Some(maybe_path) = picked {
            self.file_picker = None;
            if let Some(path) = maybe_path {
                self.load_media(path);
            }
        }
    }

    fn handle_key(&mut self, code: KeyCode) {
        if code == KeyCode::KeyU {
            if self.file_picker.is_none() {
                self.file_picker = Some(spawn_media_file_picker());
                self.set_status("SELECT VIDEO OR IMAGE...");
            }
            return;
        }
        if code == KeyCode::KeyB {
            // Cycle procedural presets seamlessly with the loaded video (if any).
            if self.use_video {
                self.use_video = false;
                self.controls.bg_preset = BackgroundPreset::AuroraGradient;
                self.bg_renderer.preset = self.controls.bg_preset;
            } else if self.controls.bg_preset == BackgroundPreset::StudioChecker
                && self.video.is_some()
            {
                self.use_video = true;
            } else {
                self.controls
                    .apply(ControlAction::CycleBackground, self.width as f32, self.height as f32);
                self.bg_renderer.preset = self.controls.bg_preset;
            }
            return;
        }

        let action = match code {
            KeyCode::KeyQ | KeyCode::BracketLeft => ControlAction::BlurDown,
            KeyCode::KeyW | KeyCode::BracketRight => ControlAction::BlurUp,
            KeyCode::KeyE => ControlAction::BlurMaskDown,
            KeyCode::KeyR => ControlAction::BlurMaskUp,
            KeyCode::KeyA => ControlAction::TintDown,
            KeyCode::KeyS => ControlAction::TintUp,
            KeyCode::KeyT => ControlAction::CycleTintColor,
            KeyCode::KeyG => ControlAction::GlareAngleCcw,
            KeyCode::KeyH => ControlAction::GlareAngleCw,
            KeyCode::KeyZ => ControlAction::ThicknessDown,
            KeyCode::KeyX => ControlAction::ThicknessUp,
            KeyCode::KeyC => ControlAction::DispersionDown,
            KeyCode::KeyV => ControlAction::DispersionUp,
            KeyCode::KeyN => ControlAction::BlobDown,
            KeyCode::KeyM => ControlAction::BlobUp,
            KeyCode::Digit1 => ControlAction::SpringStiffnessDown,
            KeyCode::Digit2 => ControlAction::SpringStiffnessUp,
            KeyCode::Digit3 => ControlAction::SpringDampingDown,
            KeyCode::Digit4 => ControlAction::SpringDampingUp,
            KeyCode::KeyP => ControlAction::PulseSpring,
            KeyCode::Space => ControlAction::TogglePause,
            KeyCode::KeyO => ControlAction::ToggleOrbit,
            KeyCode::Tab => ControlAction::ToggleHud,
            KeyCode::Backspace => ControlAction::ResetDefaults,
            _ => return,
        };
        self.controls
            .apply(action, self.width as f32, self.height as f32);
        self.bg_renderer.preset = self.controls.bg_preset;
    }

    fn render_frame(&mut self) {
        self.poll_file_picker();

        if let Some(path) = self.pending_path.take() {
            self.load_media(path);
        }

        // Reopen active video stream cleanly when window dimensions change.
        if self.use_video {
            let need_reopen = self
                .video
                .as_ref()
                .is_some_and(|v| v.dimensions() != (self.width, self.height));
            if need_reopen
                && let Some(path) = self.video.as_ref().map(|v| v.path().to_path_buf())
            {
                self.load_media(path);
            }
        }

        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32().clamp(0.0, 0.05);
        self.last_frame = now;
        if !self.controls.bg_paused {
            self.sim_time += dt;
        }

        if self.surface.is_none() {
            return;
        }
        let (w, h) = (self.width, self.height);
        if w == 0 || h == 0 {
            return;
        }
        let Some(nz_w) = NonZeroU32::new(w as u32) else {
            return;
        };
        let Some(nz_h) = NonZeroU32::new(h as u32) else {
            return;
        };

        let frame_start = Instant::now();

        let needed = w * h;
        if self.bg_buf.len() != needed {
            self.bg_buf.resize(needed, 0);
        }

        let (active_params, shapes) = self
            .controls
            .step_and_build_shapes(dt, self.sim_time, w as f32, h as f32);
        self.glass.set_params(active_params);

        // 1. Background pass (either live video stream or procedural preset) — timed separately.
        let bg_start = Instant::now();
        let mut showing_video = false;
        let mut video_err: Option<String> = None;
        if self.use_video
            && let Some(video) = self.video.as_mut()
        {
            if !self.controls.bg_paused {
                showing_video = video.sync_into(&mut self.bg_buf, w, h);
            } else {
                showing_video = video.has_frame();
            }
            video_err = video.error_message();
        }
        if let Some(err) = video_err {
            self.set_status(err);
            self.use_video = false;
            showing_video = false;
        }
        if !showing_video {
            self.bg_renderer.render(&mut self.bg_buf, w, h, self.sim_time);
        }
        let bg_ms = bg_start.elapsed().as_secs_f32() * 1000.0;

        // 2. Tidal Glass pass — timed separately from background so bottleneck is 100% transparent.
        let Some(surface) = self.surface.as_mut() else {
            return;
        };
        if self.surface_size != (w, h) {
            if surface.resize(nz_w, nz_h).is_err() {
                return;
            }
            self.surface_size = (w, h);
        }
        let Ok(mut buffer) = surface.buffer_mut() else {
            return;
        };

        let glass_start = Instant::now();
        self.glass
            .render_composited(&self.bg_buf, &mut buffer, w, h, &shapes);
        let glass_ms = glass_start.elapsed().as_secs_f32() * 1000.0;

        let total_ms = frame_start.elapsed().as_secs_f32() * 1000.0;
        self.smooth_bg_ms = ema(self.smooth_bg_ms, bg_ms);
        self.smooth_glass_ms = ema(self.smooth_glass_ms, glass_ms);
        self.smooth_frame_ms = ema(self.smooth_frame_ms, total_ms);

        let status_hint = match &self.status_msg {
            Some((text, until)) if now < *until => Some(text.as_str()),
            _ => None,
        };
        let media_label = if showing_video {
            self.video.as_ref().map(|v| v.display_name())
        } else {
            None
        };

        let metrics = FrameMetrics {
            bg_ms: self.smooth_bg_ms,
            glass_ms: self.smooth_glass_ms,
            frame_ms: self.smooth_frame_ms,
            fps: if dt > 1e-4 { (1.0 / dt).min(999.0) } else { 60.0 },
            scratch_kb: self.glass.scratch_memory_bytes() / 1024,
            media_label,
            status_hint,
        };
        self.controls.draw_hud(&mut buffer, w, h, metrics);

        let _ = buffer.present();
    }
}

#[inline]
fn ema(prev: f32, cur: f32) -> f32 {
    if prev == 0.0 {
        cur
    } else {
        prev * 0.88 + cur * 0.12
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("Tidal Glass — Native Rust Liquid Glass (Drop Video/Image or press U)")
            .with_inner_size(LogicalSize::new(INITIAL_W, INITIAL_H));
        let window = Rc::new(
            event_loop
                .create_window(attrs)
                .expect("failed to create demo window"),
        );
        let size = window.inner_size();
        self.width = size.width.max(1) as usize;
        self.height = size.height.max(1) as usize;
        self.controls = ControlState::new(self.width as f32, self.height as f32);

        let context = Context::new(Rc::clone(&window)).expect("failed to create softbuffer context");
        let surface = Surface::new(&context, Rc::clone(&window))
            .expect("failed to create softbuffer surface");

        self.window = Some(window);
        self.surface = Some(surface);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(new_size) => {
                self.width = new_size.width.max(1) as usize;
                self.height = new_size.height.max(1) as usize;
                self.controls
                    .main_pos
                    .set_target(Vec2::new(self.width as f32 * 0.5, self.height as f32 * 0.52));
            }
            WindowEvent::DroppedFile(path) => {
                self.load_media(path);
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    if code == KeyCode::Escape {
                        event_loop.exit();
                        return;
                    }
                    self.handle_key(code);
                }
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                self.dragging_main = state == ElementState::Pressed;
            }
            WindowEvent::CursorMoved { position, .. } => {
                let target = Vec2::new(position.x as f32, position.y as f32);
                if self.dragging_main {
                    self.controls.main_pos.set_target(target);
                } else if !self.controls.auto_orbit {
                    self.controls.droplet_pos.set_target(target);
                }
            }
            WindowEvent::RedrawRequested => {
                self.render_frame();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + TARGET_FRAME));
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }
}

fn main() {
    let initial_media = std::env::args_os().nth(1).map(PathBuf::from);
    let event_loop = EventLoop::new().expect("failed to create event loop");
    let mut app = App::new(initial_media);
    event_loop.run_app(&mut app).expect("event loop error");
}
