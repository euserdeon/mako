//! The switcher on a real screen, over a game: on the second display only, with a window of this
//! test's own in full screen there, drawn with Direct3D as a game's is. Nothing is typed and no
//! window takes the focus: the keys come to the switcher as its hook would hand them over.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use shell_core::{
    Appearance, DockTheme, MonitorMetrics, ScreenRect, WindowId, WindowInfo,
};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_PRESENT, DXGI_SWAP_CHAIN_DESC1,
    DXGI_FRAME_STATISTICS_MEDIA, DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIFactory2, IDXGISwapChainMedia,
};
use windows::Win32::Graphics::Gdi::{CreateSolidBrush, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, HWND_TOPMOST,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT, MWMO_INPUTAVAILABLE,
    RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SetWindowPos, ShowWindow, TranslateMessage, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP, MSG,
};
use windows::core::{Interface, PCWSTR, w};

use super::*;
use crate::dock_capture::CaptureSource;
use crate::tracker::ComStaGuard;
use crate::window::DockWakeHandle;

/// The game's picture is a clock: one of 64 greys, each for `GAME_STEP`, so that whatever the glass
/// shows of it tells how old it is.
const GAME_GREYS: u32 = 64;
const GAME_STEP: Duration = Duration::from_millis(33);

fn game_grey(step: u32) -> u32 {
    (step % GAME_GREYS) * 0x0004_0404
}

/// The app that was in front before the game.
const OTHER_APP: u32 = 0x00FF_00FF;

fn second_display() -> Option<MonitorMetrics> {
    crate::dpi::all_monitors_metrics()
        .into_iter()
        .find(|m| !m.is_primary)
        .map(|m| m.metrics)
}

fn show_plain(hwnd: HWND) {
    let off: i32 = 1;
    // SAFETY: Our own window; a plain attribute and show without activation.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&raw const off).cast(),
            size_of::<i32>() as u32,
        );
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
}

unsafe extern "system" fn plain_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: Default handling of our own test windows.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// A window over all of `at`, of one colour, as an app's: no focus taken.
fn solid_window(class: PCWSTR, at: ScreenRect, rgb: u32) -> HWND {
    // SAFETY: A class of our own, with a brush of `rgb` that lives as long as the test.
    unsafe {
        let module = GetModuleHandleW(None).unwrap();
        let bgr = ((rgb & 0xFF) << 16) | (rgb & 0xFF00) | ((rgb >> 16) & 0xFF);
        let brush: HBRUSH = CreateSolidBrush(windows::Win32::Foundation::COLORREF(bgr));
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(plain_proc),
            hInstance: module.into(),
            lpszClassName: class,
            hbrBackground: brush,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class,
            w!("Mako switcher test app"),
            WS_POPUP,
            at.x,
            at.y,
            at.width,
            at.height,
            None,
            None,
            Some(module.into()),
            None,
        )
        .unwrap()
    }
}

/// A window drawn by Direct3D over all of a display, with a flip-model swap chain as games have:
/// a new frame at each refresh, its brightness telling the time (`game_grey`).
struct Game {
    hwnd: isize,
    shown: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    /// Each colour it showed, from when.
    history: Arc<Mutex<Vec<(Instant, u32)>>>,
    thread: Option<JoinHandle<()>>,
}

impl Game {
    fn start(at: ScreenRect) -> Self {
        let shown = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let history = Arc::new(Mutex::new(Vec::new()));
        let (ready_tx, ready) = std::sync::mpsc::channel();
        let thread = {
            let (shown, stop, history) = (shown.clone(), stop.clone(), history.clone());
            std::thread::spawn(move || {
                let hwnd = solid_window(w!("MakoSwitcherTestGame"), at, 0);
                let _ = ready_tx.send(hwnd.0 as isize);
                // SAFETY: A device and swap chain of this thread's own window.
                let (device, context, chain) = unsafe {
                    let mut device: Option<ID3D11Device> = None;
                    let mut context: Option<ID3D11DeviceContext> = None;
                    D3D11CreateDevice(
                        None,
                        D3D_DRIVER_TYPE_HARDWARE,
                        Default::default(),
                        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                        None,
                        D3D11_SDK_VERSION,
                        Some(&mut device),
                        None,
                        Some(&mut context),
                    )
                    .unwrap();
                    let device = device.unwrap();
                    let factory: IDXGIFactory2 =
                        CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
                    let desc = DXGI_SWAP_CHAIN_DESC1 {
                        Width: at.width as u32,
                        Height: at.height as u32,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                        BufferCount: 2,
                        SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                        ..Default::default()
                    };
                    let chain = factory
                        .CreateSwapChainForHwnd(&device, hwnd, &desc, None, None)
                        .unwrap();
                    (device, context.unwrap(), chain)
                };
                let media: Option<IDXGISwapChainMedia> = chain.cast().ok();
                let mut mode = None;
                let start = Instant::now();
                let mut was_shown = false;
                let mut last_color = u32::MAX;
                while !stop.load(Ordering::Acquire) {
                    let now_shown = shown.load(Ordering::Acquire);
                    if now_shown != was_shown {
                        if now_shown {
                            show_plain(hwnd);
                        } else {
                            // SAFETY: Our own window.
                            let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
                        }
                        was_shown = now_shown;
                    }
                    let step = (start.elapsed().as_millis() / GAME_STEP.as_millis()) as u32;
                    let rgb = game_grey(step);
                    // SAFETY: The back buffer of this thread's own swap chain.
                    unsafe {
                        let back: ID3D11Texture2D = chain.GetBuffer(0).unwrap();
                        let mut target: Option<ID3D11RenderTargetView> = None;
                        device
                            .CreateRenderTargetView(&back, None, Some(&mut target))
                            .unwrap();
                        let c = [
                            ((rgb >> 16) & 0xFF) as f32 / 255.0,
                            ((rgb >> 8) & 0xFF) as f32 / 255.0,
                            (rgb & 0xFF) as f32 / 255.0,
                            1.0,
                        ];
                        context.ClearRenderTargetView(&target.unwrap(), &c);
                        let _ = chain.Present(1, DXGI_PRESENT(0));
                    }
                    let mut stats = DXGI_FRAME_STATISTICS_MEDIA::default();
                    // SAFETY: Reads this thread's own swap chain's statistics into a local.
                    if let Some(media) = &media
                        && unsafe { media.GetFrameStatisticsMedia(&mut stats) }.is_ok()
                        && mode != Some(stats.CompositionMode.0)
                    {
                        // 0 composed by Windows, 1 a plane of its own, 2 straight to the screen.
                        eprintln!("the game is presented in mode {}", stats.CompositionMode.0);
                        mode = Some(stats.CompositionMode.0);
                    }
                    if rgb != last_color && now_shown {
                        history.lock().unwrap().push((Instant::now(), rgb));
                        last_color = rgb;
                    }
                    let mut msg = MSG::default();
                    // SAFETY: This thread's own queue.
                    while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                        unsafe {
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                }
                // SAFETY: Our own window.
                let _ = unsafe { DestroyWindow(hwnd) };
            })
        };
        let hwnd = ready.recv().unwrap();
        Self {
            hwnd,
            shown,
            stop,
            history,
            thread: Some(thread),
        }
    }

    fn show(&self, on: bool) {
        self.shown.store(on, Ordering::Release);
    }

    /// How long before `at` it last showed `rgb`, if it ever did: zero while it still does.
    fn age_of(&self, rgb: u32, at: Instant) -> Option<Duration> {
        let history = self.history.lock().unwrap();
        let mut ended = None;
        for (since, color) in history.iter().rev() {
            if *since > at {
                ended = Some(*since);
                continue;
            }
            if *color == rgb {
                return Some(ended.map_or(Duration::ZERO, |end| at.saturating_duration_since(end)));
            }
            ended = Some(*since);
        }
        None
    }
}

impl Drop for Game {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = self.hwnd;
    }
}

/// Which of the colours the test knows `px` (`0xAARRGGBB`) is near.
fn name_of(px: u32, game: &Game, at: Instant) -> String {
    let rgb = px & 0x00FF_FFFF;
    let near = |c: u32| {
        let d = |s: u32| (((rgb >> s) & 0xFF) as i32 - ((c >> s) & 0xFF) as i32).abs();
        d(16) + d(8) + d(0) < 60
    };
    if near(OTHER_APP) {
        return "OTHER APP".into();
    }
    let grey = game_grey((((rgb >> 8) & 0xFF) + 2) / 4);
    if near(grey) {
        return match game.age_of(grey, at) {
            Some(age) => format!("game, {} ms old", age.as_millis()),
            None => "game, never shown".into(),
        };
    }
    format!("{rgb:06x}")
}

fn fake_windows(count: usize) -> Vec<WindowInfo> {
    (0..count)
        .map(|i| WindowInfo {
            id: WindowId(0x7000_0000 + i as u64),
            title: format!("App {i}"),
            exe_path: r"C:\Windows\System32\notepad.exe".into(),
            app_id: format!("switcher-test-app-{i}"),
            class_name: "MakoSwitcherTest".into(),
            pid: 0x7000 + i as u32,
            is_visible: true,
            is_minimized: false,
            is_focused: i == 0,
            is_tool_window: false,
            is_app_window: true,
            is_cloaked: false,
            has_owner: false,
            is_no_activate: false,
            is_bare_popup: false,
            is_topmost: false,
        })
        .collect()
}

/// Runs the switcher's loop for `long`, as `run_switcher_loop` does, calling `each` after each
/// frame drawn.
fn run_for(rt: &mut SwitcherRuntime, long: Duration, mut each: impl FnMut(&mut SwitcherRuntime)) {
    let start = Instant::now();
    let mut last = Instant::now();
    while start.elapsed() < long {
        let animating = rt.state.is_animating() || rt.dirty;
        let paced = if animating {
            rt.window.as_ref().and_then(SwitcherWindow::frame_handle)
        } else {
            None
        };
        let handles: Vec<HANDLE> = paced.into_iter().collect();
        // SAFETY: Waits on this thread's queue and the frame handle, for a few milliseconds.
        unsafe {
            MsgWaitForMultipleObjectsEx(Some(&handles), 4, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
        let mut msg = MSG::default();
        // SAFETY: This thread's own queue.
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let woken = WAKE_FLAGS.with(|f| f.replace(0));
        if woken & WAKE_LIVE_FRAME != 0
            && !rt.state.is_animating()
            && !rt.dirty
            && let Some(win) = &mut rt.window
        {
            win.present_live_backdrop();
            each(rt);
        }
        let picture_came = rt.held && woken & WAKE_LIVE_FRAME != 0;
        if animating && (picture_came || last.elapsed() >= rt.period.mul_f32(0.9)) {
            let held = rt.held;
            last = Instant::now();
            let asked = rt.open_asked;
            rt.tick(rt.period.as_secs_f32());
            if let (true, false, Some(asked)) = (held, rt.held, asked) {
                eprintln!("shown {:.1} ms after Alt+Tab", asked.elapsed().as_secs_f64() * 1e3);
            }
            each(rt);
        }
    }
}

fn backdrop_at_center(rt: &SwitcherRuntime) -> Option<u32> {
    let win = rt.window.as_ref()?;
    let SwitcherGlass::Shader(shader) = &win.glass else {
        return None;
    };
    let r = win.layout.win_rect;
    // The middle of the panel's bottom edge, under the drop: glass, and no icon over it.
    shader.backdrop_at(r.x + r.width / 2, r.y + r.height / 2)
}

struct Opened {
    blocked: Duration,
}

/// Opens it as `Alt+Tab` does, and how long its thread had no time for anything else: for the
/// keys too, as its hook is on it.
fn open(rt: &mut SwitcherRuntime) -> Opened {
    let start = Instant::now();
    rt.handle_key(SwitcherKeyAction::OpenForward);
    rt.tick(rt.period.as_secs_f32());
    Opened {
        blocked: start.elapsed(),
    }
}

fn close(rt: &mut SwitcherRuntime) -> Duration {
    let start = Instant::now();
    rt.handle_key(SwitcherKeyAction::Commit);
    start.elapsed()
}

/// The switcher as its service has it, on `display`, with no hook of its own.
fn switcher_on(display: MonitorMetrics, theme: DockTheme) -> (SwitcherRuntime, DCompContext) {
    OPEN_ON.with(|on| on.set(Some(display)));
    let service = create_service_window().unwrap();
    let mut rt = SwitcherRuntime::new(
        service,
        AlertLook {
            appearance: Appearance::default(),
            theme,
        },
        None,
        std::process::id(),
        Arc::new(fake_windows(5)),
        false,
        std::sync::mpsc::channel().0,
        DockWakeHandle(0),
        NextForward::default(),
    );
    rt.enabled = true;
    rt.monitor = display;
    rt.period = display_period(display.screen_rect);
    let ctx = DCompContext::new().unwrap();
    let capture = CaptureSource::start(&ctx).unwrap();
    rt.capture = Some(capture.clone());
    rt.display_captures = vec![(display.screen_rect, capture)];
    // Windows' own pace: the capture rests as it would.
    std::thread::sleep(Duration::from_millis(300));
    (rt, ctx)
}

/// Opens it over still apps of one colour each, dark to light, to be filmed: the panel goes from
/// what is behind it to its own colour and never past it, there is no flash. Each colour is opened
/// over right after it came to the front, and again once all is at rest.
#[test]
#[ignore = "live: draws on the second display, to be filmed"]
fn the_switcher_opens_over_still_apps_live() {
    let Some(display) = second_display() else {
        return;
    };
    let _com = ComStaGuard::init();
    let (mut rt, _ctx) = switcher_on(display, DockTheme::default());
    let mut apps = Vec::new();
    for mode in [shell_core::DockThemeMode::Light, shell_core::DockThemeMode::Dark] {
        rt.look.theme = DockTheme::from_mode(mode);
        rt.prepare_window();
        for (class, rgb) in [
            (w!("MakoSwitcherStill1"), 0x0020_2428),
            (w!("MakoSwitcherStill2"), 0x0060_80A0),
            (w!("MakoSwitcherStill3"), 0x00E0_E4E8),
        ] {
            let app = solid_window(class, display.screen_rect, rgb);
            show_plain(app);
            apps.push(app);
            run_for(&mut rt, Duration::from_millis(60), |_| {});
            for round in 0..2 {
                if round == 1 {
                    // The visual is being built again, as it is after each change of app.
                    rt.capture.as_ref().unwrap().request_visual_refresh();
                    run_for(&mut rt, Duration::from_millis(30), |_| {});
                }
                let _ = open(&mut rt);
                run_for(&mut rt, Duration::from_millis(500), |_| {});
                close(&mut rt);
                run_for(&mut rt, Duration::from_millis(900), |_| {});
            }
        }
    }
    rt.shut_down();
    for app in apps {
        // SAFETY: Our own windows.
        let _ = unsafe { DestroyWindow(app) };
    }
    // SAFETY: Our own window.
    let _ = unsafe { DestroyWindow(rt.service_hwnd) };
}

/// Opens and closes it over a still app while the GPU is busy, light and dark by turns, to be
/// filmed: it never comes up with the panel of the time before, not for a frame.
#[test]
#[ignore = "live: draws on the second display and keeps the GPU busy, to be filmed"]
fn the_panel_closed_before_is_never_seen_again_live() {
    let Some(display) = second_display() else {
        return;
    };
    let _com = ComStaGuard::init();
    let (mut rt, _ctx) = switcher_on(display, DockTheme::default());
    rt.prepare_window();
    let app = solid_window(w!("MakoSwitcherStill1"), display.screen_rect, 0x0020_2428);
    show_plain(app);
    run_for(&mut rt, Duration::from_millis(300), |_| {});
    let done = Arc::new(AtomicBool::new(false));
    let busy = {
        let done = done.clone();
        std::thread::spawn(move || keep_gpu_busy(&done))
    };
    for round in 0..16 {
        rt.look.theme = DockTheme::from_mode(if round % 2 == 0 {
            shell_core::DockThemeMode::Light
        } else {
            shell_core::DockThemeMode::Dark
        });
        let _ = open(&mut rt);
        run_for(&mut rt, Duration::from_millis(260), |_| {});
        close(&mut rt);
        run_for(&mut rt, Duration::from_millis(200), |_| {});
    }
    done.store(true, Ordering::Release);
    let _ = busy.join();
    rt.shut_down();
    // SAFETY: Our own windows.
    unsafe {
        let _ = DestroyWindow(app);
        let _ = DestroyWindow(rt.service_hwnd);
    }
}

/// The Docks and the captures take long turns with the device they share, as they do with a game
/// keeping the GPU busy: the switcher, on the screen and moving, draws on all the same.
#[test]
#[ignore = "live: draws on the second display"]
fn a_dock_that_draws_for_long_does_not_hold_it_up_live() {
    let Some(display) = second_display() else {
        return;
    };
    let _com = ComStaGuard::init();
    let (mut rt, _ctx) = switcher_on(display, DockTheme::default());
    rt.prepare_window();
    let app = solid_window(w!("MakoSwitcherStill1"), display.screen_rect, 0x0060_80A0);
    show_plain(app);
    run_for(&mut rt, Duration::from_millis(600), |_| {});
    let mut worst = Duration::ZERO;
    for _ in 0..4 {
        let _ = open(&mut rt);
        run_for(&mut rt, Duration::from_millis(60), |_| {});
        let dock = std::thread::spawn(|| {
            let shared = crate::gpu::Gpu::shared(None).unwrap();
            let turn = shared.turn();
            std::thread::sleep(Duration::from_millis(200));
            drop(turn);
        });
        std::thread::sleep(Duration::from_millis(10));
        for _ in 0..6 {
            rt.handle_key(SwitcherKeyAction::Next);
            let start = Instant::now();
            rt.tick(rt.period.as_secs_f32());
            worst = worst.max(start.elapsed());
            std::thread::sleep(rt.period);
        }
        dock.join().unwrap();
        close(&mut rt);
        run_for(&mut rt, Duration::from_millis(200), |_| {});
    }
    rt.shut_down();
    // SAFETY: Our own windows.
    unsafe {
        let _ = DestroyWindow(app);
        let _ = DestroyWindow(rt.service_hwnd);
    }
    eprintln!("the longest frame took {} ms", worst.as_millis());
    assert!(worst < Duration::from_millis(60), "it waited for the Dock");
}

/// Gives the GPU work for most of each 16 ms, as a game does.
fn keep_gpu_busy(done: &AtomicBool) {
    let Some((device, context)) = DCompContext::create_hardware(None) else {
        return;
    };
    let big = || crate::dock_glass::Texture::new(&device, (4096, 4096)).unwrap();
    let (one, other) = (big(), big());
    while !done.load(Ordering::Acquire) {
        // SAFETY: Two textures of this same device, alike.
        unsafe {
            for _ in 0..12 {
                context.CopyResource(&one.texture, &other.texture);
            }
            context.Flush();
        }
        std::thread::sleep(Duration::from_millis(12));
    }
}

#[test]
#[ignore = "live: draws on the second display, as a game would"]
fn switcher_over_a_game_live() {
    let Some(display) = second_display() else {
        eprintln!("no second display: nothing done");
        return;
    };
    let _com = ComStaGuard::init();
    let screen = display.screen_rect;

    let other = solid_window(w!("MakoSwitcherTestOther"), screen, OTHER_APP);
    show_plain(other);
    let game = Game::start(screen);

    let (mut rt, _ctx) = switcher_on(display, DockTheme::default());

    let t = Instant::now();
    let period = display_period(screen);
    eprintln!("display_period: {:.2} ms (no game)", t.elapsed().as_secs_f64() * 1e3);
    let _ = period;

    // 1. Over the other app, the first time: the window was made ahead, as the windows came.
    let t = Instant::now();
    rt.prepare_window();
    eprintln!("window made ahead, hidden: {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
    run_for(&mut rt, Duration::from_millis(300), |_| {});
    let first = open(&mut rt);
    eprintln!("open #1: {:.1} ms", first.blocked.as_secs_f64() * 1e3);
    run_for(&mut rt, Duration::from_millis(500), |_| {});
    eprintln!(
        "over the other app, the glass shows: {}",
        backdrop_at_center(&rt).map_or("nothing".into(), |px| name_of(px, &game, Instant::now()))
    );
    eprintln!("close: {:.1} ms", close(&mut rt).as_secs_f64() * 1e3);
    run_for(&mut rt, Duration::from_millis(400), |_| {});

    // 2. The game comes to the front, full screen, and keeps drawing.
    game.show(true);
    std::thread::sleep(Duration::from_millis(2500));
    let t = Instant::now();
    let _ = display_period(screen);
    eprintln!("display_period: {:.2} ms (game)", t.elapsed().as_secs_f64() * 1e3);

    let mut other_seen = 0;
    // Closed for as long as it takes the capture to rest under the game, and rest deeply.
    for (round, rest) in [2500, 2500, 7000, 7000].into_iter().enumerate() {
        let opened_at = Instant::now();
        let opened = open(&mut rt);
        let mut seen: Vec<(Duration, String)> = Vec::new();
        if let Some(px) = backdrop_at_center(&rt) {
            seen.push((opened.blocked, name_of(px, &game, Instant::now())));
        }
        run_for(&mut rt, Duration::from_millis(400), |rt| {
            if let Some(px) = backdrop_at_center(rt) {
                let name = name_of(px, &game, Instant::now());
                if seen.last().is_none_or(|(_, last)| *last != name) {
                    seen.push((opened_at.elapsed(), name));
                }
            }
        });
        other_seen += seen.iter().filter(|(_, name)| name == "OTHER APP").count();
        eprintln!(
            "over the game, round {round}: open blocked {:.1} ms; glass: {:?}",
            opened.blocked.as_secs_f64() * 1e3,
            seen.iter()
                .map(|(at, name)| format!("{}ms {name}", at.as_millis()))
                .collect::<Vec<_>>()
        );
        eprintln!("close: {:.1} ms", close(&mut rt).as_secs_f64() * 1e3);
        run_for(&mut rt, Duration::from_millis(rest), |_| {});
    }

    // 3. Pressed fast, again and again: what the thread with the hook on it is kept from.
    let mut worst = Duration::ZERO;
    let mut total = Duration::ZERO;
    for round in 0..12 {
        if round % 4 == 3 {
            // A window came or went meanwhile: the loop makes its window ahead.
            rt.update_windows(&fake_windows(5 + round % 2));
            let t = Instant::now();
            rt.prepare_window();
            eprintln!("window made ahead: {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
            run_for(&mut rt, Duration::from_millis(150), |_| {});
        }
        let opened = open(&mut rt);
        run_for(&mut rt, Duration::from_millis(40), |_| {});
        let closed = close(&mut rt);
        run_for(&mut rt, Duration::from_millis(40), |_| {});
        worst = worst.max(opened.blocked).max(closed);
        total += opened.blocked + closed;
        eprintln!(
            "fast {round}: open {:.1} ms, close {:.1} ms",
            opened.blocked.as_secs_f64() * 1e3,
            closed.as_secs_f64() * 1e3
        );
    }
    eprintln!(
        "fast presses: worst {:.1} ms, mean {:.1} ms",
        worst.as_secs_f64() * 1e3,
        total.as_secs_f64() * 1e3 / 24.0
    );

    // 4. The pointer over it, going from app to app at each frame, as a hand on the mouse does.
    let opened = open(&mut rt);
    rt.pointer = PointerRest {
        at: None,
        used: true,
    };
    let layout = rt.window.as_ref().unwrap().layout;
    let mut slot = 0usize;
    let mut frames = Vec::new();
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(600) {
        slot = (slot + 1) % rt.state.entries().len();
        let tile = layout.slot_rect(slot, rt.state.scroll_slot());
        let (x, y) = (tile.x + tile.width / 2.0, tile.y + tile.height / 2.0);
        let t = Instant::now();
        rt.handle_pointer(PointerEvent::Move(x, y));
        rt.tick(rt.period.as_secs_f32());
        frames.push(t.elapsed());
        let period = rt.period;
        run_for(&mut rt, period, |_| {});
    }
    let worst = frames.iter().max().copied().unwrap_or_default();
    let mean = frames.iter().sum::<Duration>() / frames.len().max(1) as u32;
    eprintln!(
        "hover: open {:.1} ms, {} frames, worst {:.1} ms, mean {:.1} ms",
        opened.blocked.as_secs_f64() * 1e3,
        frames.len(),
        worst.as_secs_f64() * 1e3,
        mean.as_secs_f64() * 1e3
    );
    close(&mut rt);
    run_for(&mut rt, Duration::from_millis(300), |_| {});

    rt.shut_down();
    game.show(false);
    drop(game);
    // SAFETY: Our own windows.
    unsafe {
        let _ = DestroyWindow(other);
        let _ = DestroyWindow(rt.service_hwnd);
    }
    assert_eq!(other_seen, 0, "the glass over the game showed the app that was there before");
}
