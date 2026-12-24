//! What reaches the screen of a surface drawn once a refresh, by when in the refresh it is handed
//! over. On the first display, with a window that shows nothing: all of it is transparent, no
//! click lands on it and it never takes the focus.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, ID3D11RenderTargetView,
    ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIOutput;
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromPoint};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE,
    PeekMessageW, RegisterClassExW, SW_SHOWNOACTIVATE, ShowWindow, WNDCLASSEXW,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

use crate::dcomp::{DCompContext, DCompWindowSurface};
use crate::display_clock::output_of;
use crate::glass_menu::HighResTimer;

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: Plain default handling.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

fn unseen_window(size: i32) -> HWND {
    // SAFETY: A class and a window of this test's own.
    unsafe {
        let module = GetModuleHandleW(None).unwrap();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc),
            hInstance: module.into(),
            lpszClassName: w!("MakoPaceTest"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_NOREDIRECTIONBITMAP,
            w!("MakoPaceTest"),
            w!(""),
            WS_POPUP,
            200, 200, size, size,
            None, None, Some(module.into()), None,
        )
        .unwrap()
    }
}

fn target(gpu: &crate::gpu::Gpu, size: u32) -> (ID3D11Texture2D, ID3D11RenderTargetView) {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: size, Height: size, MipLevels: 1, ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
        ..Default::default()
    };
    let (mut texture, mut view) = (None, None);
    // SAFETY: Creates a texture and a view of it.
    unsafe {
        gpu.device().CreateTexture2D(&desc, None, Some(&mut texture)).unwrap();
        gpu.device().CreateRenderTargetView(texture.as_ref().unwrap(), None, Some(&mut view)).unwrap();
    }
    (texture.unwrap(), view.unwrap())
}

struct Seen { at_ticks: usize, shown: u32, refreshes: u32, empty: u32, skipped: u32, longest: u32, late_ms: f64 }

fn run(ctx: &DCompContext, surface: &DCompWindowSurface, output: &IDXGIOutput, settle: Duration, vsync: bool, secs: f64) -> Seen {
    let timer = HighResTimer::new().unwrap();
    let mut looks: Vec<(u32, u32)> = Vec::new();
    let look = |looks: &mut Vec<(u32, u32)>| {
        // Now and then an older answer comes after a newer one.
        if let Some(now) = surface.last_shown()
            && looks.last().is_none_or(|last| now.0 > last.0 && now.1 >= last.1)
        {
            looks.push(now);
        }
    };
    let end = Instant::now() + Duration::from_secs_f64(secs);
    let mut work = Vec::new();
    // As the Dock counts them: one look a tick.
    let (mut ticks, mut frames) = (Vec::new(), 0usize);
    while Instant::now() < end {
        // SAFETY: Plain waits and messages of this thread.
        unsafe {
            let _ = output.WaitForVBlank();
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() { DispatchMessageW(&msg); }
        }
        let at = Instant::now();
        look(&mut looks);
        if !settle.is_zero() && let Some(done) = timer.arm(settle) {
            // SAFETY: This thread's own timer.
            unsafe { WaitForSingleObject(done, 20) };
        }
        look(&mut looks);
        if let Some(now) = surface.last_shown() && ticks.last() != Some(&now.0) { ticks.push(now.0); }
        frames += 1;
        let began = Instant::now();
        let back = surface.backbuffer().unwrap();
        let mut view = None;
        {
            let turn = ctx.gpu().turn();
            // SAFETY: Clears the back buffer to nothing at all.
            unsafe {
                ctx.device().CreateRenderTargetView(&back, None, Some(&mut view)).unwrap();
                turn.ClearRenderTargetView(view.as_ref().unwrap(), &[0.0; 4]);
            }
            drop(back);
            if vsync { surface.present_gpu_vsync() } else { surface.present_gpu() }.unwrap();
        }
        work.push(began.elapsed().as_secs_f64() * 1e3);
        // Looked at again and again: none that is shown goes by unseen.
        while at.elapsed() < Duration::from_micros(7600) {
            look(&mut looks);
            std::thread::sleep(Duration::ZERO);
            std::hint::spin_loop();
        }
    }
    let looks = &looks[4.min(looks.len())..];
    let mut seen = Seen { at_ticks: 100 * ticks.len() / frames.max(1), shown: 0, refreshes: 0, empty: 0, skipped: 0, longest: 0, late_ms: 0.0 };
    for pair in looks.windows(2) {
        let (p, r) = (pair[1].0.wrapping_sub(pair[0].0), pair[1].1.wrapping_sub(pair[0].1));
        seen.shown += 1; seen.refreshes += r; seen.empty += r.saturating_sub(1);
        seen.skipped += p.saturating_sub(1); seen.longest = seen.longest.max(r);
    }
    work.sort_by(f64::total_cmp);
    seen.late_ms = work[(work.len() - 1) * 99 / 100];
    seen
}

#[test]
#[ignore = "live: a window that shows nothing on the first display, for about a minute"]
fn what_reaches_the_screen_by_when_it_is_handed_over_live() {
    // SAFETY: Priority of this thread; a pure query for the first display.
    let display = unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
        MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTONEAREST)
    };
    let output = output_of(display).unwrap();
    let ctx = DCompContext::new().unwrap();
    let hwnd = unseen_window(64);
    let surface = ctx.create_surface(hwnd, 64, 64, false).unwrap();
    // SAFETY: Shown without the focus; nothing of it is seen.
    let _ = unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
    let passes = std::env::var("PACE_LOAD").ok().and_then(|n| n.parse().ok()).unwrap_or(0u32);
    let stop = Arc::new(AtomicBool::new(false));
    // As the overlay of an animation: its own thread, with the same device.
    let load = (passes > 0).then(|| {
        // Or as another program's, with a device of its own.
        let gpu = if std::env::var_os("PACE_OTHER").is_some() { crate::gpu::Gpu::alone(None).unwrap() } else { ctx.gpu().clone() };
        let stop = Arc::clone(&stop);
        std::thread::spawn(move || {
            let (_texture, view) = target(&gpu, 4096);
            // SAFETY: The same display as above.
            let output = output_of(unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTONEAREST) }).unwrap();
            while !stop.load(Ordering::Relaxed) {
                // SAFETY: A plain wait, and clears of a texture nobody sees.
                unsafe {
                    let _ = output.WaitForVBlank();
                    let turn = gpu.turn();
                    for n in 0..passes { turn.ClearRenderTargetView(&view, &[n as f32 / passes as f32, 0.5, 0.5, 1.0]); }
                    turn.Flush();
                }
            }
        })
    });
    for priority in [0, 7, 0, 7] {
        use windows::core::Interface;
        let device: windows::Win32::Graphics::Dxgi::IDXGIDevice = ctx.device().cast().unwrap();
        // SAFETY: How soon the GPU takes up what this device asks of it.
        let set = unsafe { device.SetGPUThreadPriority(priority) };
        eprintln!("load {passes} priority {priority}: {set:?}");
        let vsync = false;
        for settle in [3300u64, 4200] {
            let seen = run(&ctx, &surface, &output, Duration::from_micros(settle), vsync, 2.5);
            eprintln!(
                "load {passes} vsync {vsync} +{:.1} ms: shown {} of {} ({:.0}%), refreshes with nothing new {}, frames never seen {}, longest {}, p99 work {:.2} ms, one look a tick saw {}%",
                settle as f64 / 1e3, seen.shown, seen.refreshes, 100.0 * f64::from(seen.shown) / f64::from(seen.refreshes.max(1)),
                seen.empty, seen.skipped, seen.longest, seen.late_ms, seen.at_ticks
            );
        }
    }
    stop.store(true, Ordering::Relaxed);
    if let Some(load) = load { load.join().unwrap(); }
    drop(surface);
    // SAFETY: This test's own window.
    let _ = unsafe { DestroyWindow(hwnd) };
}

/// Watches for as many seconds as `PACE_WATCH` says and tells, by the quarter second, what of a
/// steady motion reached the screen and what DWM put together: to be read next to Mako's log.
#[test]
#[ignore = "live: a window that shows nothing on the first display, for minutes"]
fn what_reaches_the_screen_while_mako_is_used_live() {
    use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo};
    // SAFETY: Priority of this thread; a pure query for the first display.
    let display = unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
        MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTONEAREST)
    };
    let output = output_of(display).unwrap();
    let ctx = DCompContext::new().unwrap();
    let hwnd = unseen_window(64);
    let surface = ctx.create_surface(hwnd, 64, 64, false).unwrap();
    // SAFETY: Shown without the focus; nothing of it is seen.
    let _ = unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
    let timer = HighResTimer::new().unwrap();
    let pause = |time: Duration| {
        if let Some(done) = timer.arm(time) {
            // SAFETY: This thread's own timer.
            unsafe { WaitForSingleObject(done, 20) };
        }
    };
    let composed = || {
        let mut info = DWM_TIMING_INFO { cbSize: size_of::<DWM_TIMING_INFO>() as u32, ..Default::default() };
        // SAFETY: Read-only query into a sized local.
        unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut info) }.map_or(0, |()| info.cFrame)
    };
    let secs = std::env::var("PACE_WATCH").ok().and_then(|n| n.parse().ok()).unwrap_or(60u64);
    let end = Instant::now() + Duration::from_secs(secs);
    let (mut last, mut last_vblank, mut frames) = (None::<(u32, u32)>, Instant::now(), composed());
    let (mut began, mut vblanks, mut shown, mut refreshes, mut longest, mut late) = (Instant::now(), 0u32, 0u32, 0u32, 0u32, 0f64);
    while Instant::now() < end {
        // SAFETY: Plain waits and messages of this thread.
        unsafe {
            let _ = output.WaitForVBlank();
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() { DispatchMessageW(&msg); }
        }
        late = late.max(last_vblank.elapsed().as_secs_f64() * 1e3);
        last_vblank = Instant::now();
        vblanks += 1;
        let mut look = || {
            let Some(now) = surface.last_shown() else { return };
            if let Some(before) = last {
                if now.0 <= before.0 || now.1 < before.1 { return; }
                shown += 1; refreshes += now.1 - before.1; longest = longest.max(now.1 - before.1);
            }
            last = Some(now);
        };
        look(); pause(Duration::from_micros(1500)); look(); pause(Duration::from_micros(1500)); look();
        pause(Duration::from_micros(1000));
        let back = surface.backbuffer().unwrap();
        let mut view = None;
        {
            let turn = ctx.gpu().turn();
            // SAFETY: Clears the back buffer to nothing at all.
            unsafe {
                ctx.device().CreateRenderTargetView(&back, None, Some(&mut view)).unwrap();
                turn.ClearRenderTargetView(view.as_ref().unwrap(), &[0.0; 4]);
            }
            drop(back);
            surface.present_gpu().unwrap();
        }
        look(); pause(Duration::from_micros(1200)); look();
        if began.elapsed() >= Duration::from_millis(250) {
            let now = composed();
            let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis();
            eprintln!("pace {ms} vblanks {vblanks} dwm {} shown {shown} of {refreshes} longest {longest} latest vblank {late:.1}", now.saturating_sub(frames));
            frames = now; began = Instant::now();
            (vblanks, shown, refreshes, longest, late) = (0, 0, 0, 0, 0.0);
        }
    }
    drop(surface);
    // SAFETY: This test's own window.
    let _ = unsafe { DestroyWindow(hwnd) };
}

/// How a frame is made to be there in time.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Way {
    /// As the Dock did: above normal, one frame at a time.
    Before,
    /// Scheduled as sound is (MMCSS).
    Scheduled,
    /// That, with a frame always ready before the one that is due.
    Ahead,
    /// Scheduled, and first at the GPU.
    First,
}

/// When, whether DWM was scheduled as sound is, frames shown, refreshes, the longest one stayed,
/// and the latest a refresh was told of.
type Quarter = (u128, bool, u32, u32, u32, f64);

fn follow_one(way: Way, secs: u64, boosted: &AtomicBool) -> Vec<Quarter> {
    use windows::Win32::System::Threading::{
        AVRT_PRIORITY_HIGH, AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW,
        AvSetMmThreadPriority,
    };
    use windows::core::Interface;
    // SAFETY: This thread's own scheduling; a pure query for the first display.
    let (display, task) = unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
        let mut index = 0;
        let task = (way != Way::Before)
            .then(|| AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut index).unwrap());
        if let Some(task) = task {
            AvSetMmThreadPriority(task, AVRT_PRIORITY_HIGH).unwrap();
        }
        (MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTONEAREST), task)
    };
    let output = output_of(display).unwrap();
    let alone = crate::dcomp::DCompAlone::new().unwrap();
    if way == Way::First {
        let device: windows::Win32::Graphics::Dxgi::IDXGIDevice = alone.device().cast().unwrap();
        // SAFETY: How soon the GPU takes up what this device asks of it.
        unsafe { device.SetGPUThreadPriority(7) }.unwrap();
    }
    let hwnd = unseen_window(32);
    let surface = alone.create_surface(hwnd, 32, 32, false).unwrap();
    // SAFETY: Shown without the focus; nothing of it is seen.
    let _ = unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
    let timer = HighResTimer::new().unwrap();
    let mut out = Vec::new();
    let end = Instant::now() + Duration::from_secs(secs);
    let (mut last, mut last_vblank) = (None::<(u32, u32)>, Instant::now());
    let (mut shown, mut refreshes, mut longest, mut late) = (0u32, 0u32, 0u32, 0f64);
    let mut began = Instant::now();
    let mut primed = false;
    while Instant::now() < end {
        // SAFETY: Plain waits and messages of this thread.
        unsafe {
            let _ = output.WaitForVBlank();
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
        }
        late = late.max(last_vblank.elapsed().as_secs_f64() * 1e3);
        last_vblank = Instant::now();
        let mut until = |time: u64| {
            let at = Duration::from_micros(time);
            loop {
                if let Some(now) = surface.last_shown() {
                    match last {
                        Some((p, r)) if now.0 <= p || now.1 < r => {}
                        Some((_, r)) => {
                            shown += 1;
                            refreshes += now.1 - r;
                            longest = longest.max(now.1 - r);
                            last = Some(now);
                        }
                        None => last = Some(now),
                    }
                }
                let gone = last_vblank.elapsed();
                if gone >= at {
                    break;
                }
                if let Some(done) = timer.arm((at - gone).min(Duration::from_micros(700))) {
                    // SAFETY: This thread's own timer.
                    unsafe { WaitForSingleObject(done, 20) };
                }
            }
        };
        until(4170);
        let frames = if way == Way::Ahead && !primed { 2 } else { 1 };
        for _ in 0..frames {
            let back = surface.backbuffer().unwrap();
            let mut view = None;
            // SAFETY: Clears the back buffer to nothing at all.
            unsafe {
                alone.device().CreateRenderTargetView(&back, None, Some(&mut view)).unwrap();
                alone.immediate_context().ClearRenderTargetView(view.as_ref().unwrap(), &[0.0; 4]);
            }
            drop(back);
            if way == Way::Ahead {
                surface.present_gpu_vsync().unwrap();
            } else {
                surface.present_gpu().unwrap();
            }
        }
        primed = true;
        until(6900);
        if began.elapsed() >= Duration::from_millis(250) {
            let ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis();
            out.push((ms, boosted.load(Ordering::Relaxed), shown, refreshes, longest, late));
            // A frame ahead that was used up is made again.
            primed = longest <= 1;
            began = Instant::now();
            (shown, refreshes, longest, late) = (0, 0, 0, 0.0);
        }
    }
    drop(surface);
    // SAFETY: This test's own window and scheduling.
    unsafe {
        let _ = DestroyWindow(hwnd);
        if let Some(task) = task {
            let _ = AvRevertMmThreadCharacteristics(task);
        }
    }
    out
}

/// The ways next to each other, under whatever goes on meanwhile. For 20 s at a time DWM is asked
/// to be scheduled as sound is, and for 20 s it is not.
#[test]
#[ignore = "live: windows that show nothing on the first display, for minutes"]
fn which_way_reaches_the_screen_live() {
    use windows::Win32::Graphics::Dwm::DwmEnableMMCSS;
    let secs = std::env::var("PACE_WATCH").ok().and_then(|n| n.parse().ok()).unwrap_or(40u64);
    let boosted = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let boosted = &boosted;
        let runs: Vec<_> = [Way::Before, Way::Scheduled, Way::Ahead, Way::First]
            .into_iter()
            .map(|way| (way, scope.spawn(move || follow_one(way, secs, boosted))))
            .collect();
        let end = Instant::now() + Duration::from_secs(secs);
        let mut on = false;
        while Instant::now() < end {
            // SAFETY: Asks for DWM's own scheduling, for as long as this process lives.
            let set = unsafe { DwmEnableMMCSS(on) };
            boosted.store(on && set.is_ok(), Ordering::Relaxed);
            let left = end.saturating_duration_since(Instant::now());
            std::thread::sleep(Duration::from_secs(20).min(left));
            on = !on;
        }
        // SAFETY: As above.
        let _ = unsafe { DwmEnableMMCSS(false) };
        for (way, run) in runs {
            for (ms, dwm, shown, refreshes, longest, late) in run.join().unwrap() {
                eprintln!(
                    "way {way:?} {ms} dwm {dwm} shown {shown} of {refreshes} longest {longest} late {late:.1}"
                );
            }
        }
    });
}

/// The glass's own capture of `display`, for a Dock and a menu bar where they would be, told of the
/// windows as the Dock's tracker tells it.
fn the_real_capture(display: shell_core::ScreenRect, stop: &AtomicBool) -> Result<u32, String> {
    use shell_core::ScreenRect;
    let (dock, bar) = (unseen_window(8), unseen_window(8));
    let adapter = crate::dock_capture::adapter_for_rect(display).ok_or("no adapter")?;
    let capture = crate::dock_capture::DockCapture::start_dwm_visual(dock, &[], adapter)
        .map_err(|e| e.to_string())?;
    let source = capture.source();
    let under = source.subscribe(bar).ok_or("no second client")?;
    let (w, h) = (display.width, display.height);
    let glass = ScreenRect::new(display.x + w / 5, display.bottom() - h / 8, w * 3 / 5, h / 8);
    let strip = ScreenRect::new(display.x, display.y, w, 60);
    capture.request(glass, (glass.width as u32, glass.height as u32));
    under.request(strip, (strip.width as u32, strip.height as u32));
    under.keep_clear(Some(ScreenRect::new(display.x, display.y, w, 28)));
    let order = || crate::window_query::shown_front_to_back(|_, _| false);
    let (mut before, mut again, mut told) = (order(), None::<Instant>, 0);
    let mut msg = MSG::default();
    while !stop.load(Ordering::Relaxed) {
        // SAFETY: Messages of this thread's windows.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
        }
        let now = order();
        if now != before {
            before = now;
            told += 1;
            source.request_visual_refresh();
            again = Some(Instant::now() + Duration::from_millis(600));
        } else if again.is_some_and(|at| Instant::now() >= at) {
            again = None;
            told += 1;
            source.request_visual_refresh();
        }
        std::thread::sleep(Duration::from_millis(16));
    }
    drop((under, source, capture));
    // SAFETY: This test's own windows.
    unsafe {
        let _ = DestroyWindow(dock);
        let _ = DestroyWindow(bar);
    }
    Ok(told)
}

/// Captures both displays in the way `PACE_BARE` (a file) says, changed as the file is, for as long
/// as `PACE_WATCH` says: `full`, `strips` (where the Dock and the bar are), `one` (the Dock's) or
/// `loop` (the glass's own capture; `loopold`: with nothing spared), or anything else for none. To
/// be watched by the test above, with Mako's own capture put aside.
#[test]
#[ignore = "live: captures the displays, and shows nothing"]
fn a_capture_as_asked_live() {
    use shell_core::ScreenRect;
    let secs = std::env::var("PACE_WATCH").ok().and_then(|n| n.parse().ok()).unwrap_or(30u64);
    let file = std::env::var("PACE_BARE").unwrap();
    let ways = || std::fs::read_to_string(&file).unwrap_or_default().trim().to_owned();
    let end = Instant::now() + Duration::from_secs(secs);
    let displays: Vec<ScreenRect> =
        crate::dpi::all_monitors_metrics().iter().map(|m| m.metrics.screen_rect).collect();
    let mut way = String::new();
    while Instant::now() < end {
        let next = ways();
        if next == way {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        }
        way = next;
        if let Some(file) = std::env::var_os("MAKO_TRIAL_FILE") {
            std::fs::write(file, if way == "loopold" { "spared" } else { "" }).unwrap();
        }
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let (stop, way_now) = (&stop, way.as_str());
            let runs: Vec<_> = displays
                .iter()
                .filter_map(|d| {
                    let bar = ScreenRect::new(d.x, d.y, d.width, 44);
                    let dock = ScreenRect::new(d.x, d.bottom() - 150, d.width, 150);
                    let every = way_now.strip_prefix("rest").and_then(|ms| ms.parse().ok());
                    let real = way_now.starts_with("loop");
                    let strips = match way_now {
                        _ if real => Vec::new(),
                        "full" => vec![*d],
                        _ if every.is_some() => vec![*d],
                        "strips" => vec![bar, dock],
                        "one" => vec![dock],
                        _ => return None,
                    };
                    let bounds = *d;
                    Some(scope.spawn(move || {
                        if real {
                            return the_real_capture(bounds, stop);
                        }
                        crate::dwm_capture::bare_capture(
                            bounds,
                            &strips,
                            &[],
                            every.map(Duration::from_millis),
                            stop,
                        )
                    }))
                })
                .collect();
            while Instant::now() < end && ways() == way_now {
                std::thread::sleep(Duration::from_millis(100));
            }
            stop.store(true, Ordering::Relaxed);
            for run in runs {
                eprintln!("bare {way_now}: {:?}", run.join().unwrap());
            }
        });
    }
}

/// How long whoever presents stands still while another program has the card busy, by the kind of
/// surface: `cargo test -p platform-windows --lib a_busy_card_holds_a_present_live -- --ignored --nocapture`
#[test]
#[ignore = "live: a window that shows nothing on the second display, for some seconds"]
fn a_busy_card_holds_a_present_live() {
    let displays = crate::dpi::all_monitors_metrics();
    let Some(second) = displays.iter().map(|m| m.metrics.screen_rect).find(|r| r.x < 0) else {
        return;
    };
    let (waits, ..) = presents((second.x + 100, second.y + 100), false, true);
    let (longest, shown, _) = presents((second.x + 100, second.y + 100), true, true);
    assert!(waits > Duration::from_millis(50), "the card was not busy: {waits:?}");
    assert!(longest < Duration::from_millis(5) && shown > 5, "{longest:?}, {shown} shown");
}

/// With the card free no frame is let go, at the pace of the first display.
#[test]
#[ignore = "live: a window that shows nothing on the first display, for some seconds"]
fn a_free_card_takes_every_present_live() {
    for _ in 0..3 {
        let (waited, by_waiting, _) = presents((200, 200), false, false);
        let (longest, shown, left) = presents((200, 200), true, false);
        eprintln!("waiting {waited:?} for {by_waiting} shown; asking {longest:?} for {shown}, {left} let go");
        assert!(left * 100 <= shown, "{left} of {shown} let go");
    }
}

/// A second of frames, one a refresh, in a window that shows nothing: the longest present, how many
/// were shown and how many let go.
fn presents(at: (i32, i32), asks: bool, busy: bool) -> (Duration, u32, u32) {
    use windows::Win32::UI::WindowsAndMessaging::{SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos};
    let ctx = DCompContext::new().unwrap();
    let hwnd = unseen_window(64);
    // SAFETY: This test's own window; shown without the focus, and nothing of it is seen.
    let display = unsafe {
        SetWindowPos(hwnd, None, at.0, at.1, 0, 0, SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER).unwrap();
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        MonitorFromPoint(POINT { x: at.0, y: at.1 }, MONITOR_DEFAULTTONEAREST)
    };
    let output = output_of(display).unwrap();
    let surface = ctx.create_surface(hwnd, 64, 64, false).unwrap();
    let busy = busy.then(|| crate::gpu::busy::Busy::with(Duration::from_millis(100)));
    std::thread::sleep(Duration::from_millis(250));
    let (since, mut longest, mut shown, mut left) = (Instant::now(), Duration::ZERO, 0, 0);
    while since.elapsed() < Duration::from_millis(1100) {
        // SAFETY: A plain wait for the display's refresh.
        let _ = unsafe { output.WaitForVBlank() };
        let gpu = ctx.gpu();
        let turn = gpu.turn();
        let mut view = None;
        // SAFETY: Clears the surface to nothing.
        unsafe {
            let back = surface.backbuffer().unwrap();
            gpu.device().CreateRenderTargetView(&back, None, Some(&mut view)).unwrap();
            turn.ClearRenderTargetView(view.as_ref().unwrap(), &[0.0; 4]);
        }
        let began = Instant::now();
        let there = if asks { surface.present_gpu_unless_busy() } else { surface.present_gpu().map(|()| true) };
        longest = longest.max(began.elapsed());
        *(if there.unwrap() { &mut shown } else { &mut left }) += 1;
    }
    drop((busy, surface));
    // SAFETY: As above.
    let _ = unsafe { DestroyWindow(hwnd) };
    eprintln!("asks {asks}: longest present {longest:?}; {shown} shown, {left} let go");
    (longest, shown, left)
}
