//! Watches the second display, frame by frame, as animations start under a Dock.

use super::renderer::{ActiveAnimation, AnimKind, OverlayRenderer};
use super::capture::{
    GpuTexture, SnapshotCache, create_winrt_d3d_device,
};
use super::{
    DockPlace, follow_activation, look_before_activation, poll_in_flight_captures,
    schedule_live_secondary_capture,
};
use super::hooks::KnownWindowRegistry;
use crate::dwm_capture::{WakeEvent, create_immutable_bgra_srv};
use shell_core::ScreenRect;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::CreateSolidBrush;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, PCWSTR, w};

const MAGENTA: u32 = 0x00FF_00FF;
const BLUE: u32 = 0x0000_00FF;
const GREEN: u32 = 0x0000_FF00;

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: Plain default handling.
    unsafe { DefWindowProcW(h, m, w, l) }
}

fn colour_window(class: PCWSTR, rgb: u32, r: ScreenRect) -> HWND {
    let bgr = ((rgb & 0xFF) << 16) | (rgb & 0xFF00) | (rgb >> 16);
    // SAFETY: A test-owned popup that never takes the focus.
    unsafe {
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            lpszClassName: class,
            hbrBackground: CreateSolidBrush(COLORREF(bgr)),
            ..Default::default()
        };
        RegisterClassW(&raw const wc);
        let h = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class,
            w!(""),
            WS_POPUP,
            r.x,
            r.y,
            r.width,
            r.height,
            None,
            None,
            None,
            None,
        )
        .expect("window");
        let off = 1i32;
        let _ = windows::Win32::Graphics::Dwm::DwmSetWindowAttribute(
            h,
            windows::Win32::Graphics::Dwm::DWMWA_TRANSITIONS_FORCEDISABLED,
            (&raw const off).cast(),
            4,
        );
        h
    }
}

fn show(h: HWND, on: bool) {
    // SAFETY: Test-owned window.
    let _ = unsafe { ShowWindow(h, if on { SW_SHOWNOACTIVATE } else { SW_HIDE }) };
    pump();
}

fn pump() {
    let mut m = MSG::default();
    // SAFETY: This thread's own messages.
    unsafe {
        while PeekMessageW(&raw mut m, None, 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&raw const m);
        }
    }
}

/// The second display, the only one these tests may draw on.
fn second_display() -> Option<(IDXGIAdapter, IDXGIOutput1, ScreenRect)> {
    // SAFETY: Plain enumeration.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        for a in 0.. {
            let Ok(adapter) = factory.EnumAdapters(a) else { break };
            for o in 0.. {
                let Ok(output) = adapter.EnumOutputs(o) else { break };
                let d = output.GetDesc().ok()?.DesktopCoordinates;
                if (d.left, d.top) != (0, 0) {
                    let r = ScreenRect::new(d.left, d.top, d.right - d.left, d.bottom - d.top);
                    return Some((adapter, output.cast().ok()?, r));
                }
            }
        }
        None
    }
}

/// Every frame the display showed until `stop`: when, and the colour at each of `points`.
fn record(points: Vec<(i32, i32)>, stop: Arc<AtomicBool>, ready: Arc<AtomicBool>) -> Vec<(Instant, Vec<u32>)> {
    let (adapter, output, display) = second_display().expect("display");
    let (mut dev, mut ctx) = (None, None);
    let mut seen = Vec::new();
    // SAFETY: Test-owned device; mapped pixel read in bounds.
    unsafe {
        D3D11CreateDevice(
            &adapter,
            windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Default::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&raw mut dev),
            None,
            Some(&raw mut ctx),
        )
        .expect("device");
        let (dev, ctx) = (dev.unwrap(), ctx.unwrap());
        let dup = output.DuplicateOutput(&dev).expect("duplication");
        let desc = D3D11_TEXTURE2D_DESC {
            Width: points.len() as u32,
            Height: 1,
            MipLevels: 1,
            ArraySize: 1,
            Format: Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut staging = None;
        dev.CreateTexture2D(&raw const desc, None, Some(&raw mut staging)).expect("staging");
        let staging = staging.unwrap();
        ready.store(true, Ordering::Release);
        while !stop.load(Ordering::Acquire) {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res = None;
            if dup.AcquireNextFrame(50, &raw mut info, &raw mut res).is_err() {
                continue;
            }
            if info.LastPresentTime != 0
                && let Some(tex) = res.and_then(|r| r.cast::<ID3D11Texture2D>().ok())
            {
                for (i, &(x, y)) in points.iter().enumerate() {
                    let (x, y) = ((x - display.x) as u32, (y - display.y) as u32);
                    let b = D3D11_BOX { left: x, top: y, front: 0, right: x + 1, bottom: y + 1, back: 1 };
                    ctx.CopySubresourceRegion(&staging, 0, i as u32, 0, 0, &tex, 0, Some(&raw const b));
                }
                let mut m = D3D11_MAPPED_SUBRESOURCE::default();
                ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&raw mut m)).expect("map");
                let px = std::slice::from_raw_parts(m.pData.cast::<u32>(), points.len());
                seen.push((Instant::now(), px.iter().map(|p| p & 0xFF_FFFF).collect()));
                ctx.Unmap(&staging, 0);
            }
            let _ = dup.ReleaseFrame();
        }
    }
    seen
}

fn picture(r: &OverlayRenderer, rgb: u32) -> GpuTexture {
    let (w, h) = (1920u32, 1052u32);
    let px = vec![0xFF00_0000 | rgb; (w * h) as usize];
    let wp = create_immutable_bgra_srv(r.dcomp().device(), w, h, &px).unwrap();
    // SAFETY: Valid SRV of a 2D texture.
    let tex = unsafe { wp.srv.GetResource() }.unwrap().cast().unwrap();
    GpuTexture { _texture: tex, srv: wp.srv, bytes: (w * h * 4) as usize }
}

fn anim(kind: AnimKind, hwnd: isize, tex: GpuTexture, display: ScreenRect, src: ScreenRect) -> ActiveAnimation {
    ActiveAnimation {
        hwnd,
        kind,
        started: false,
        started_at: Instant::now(),
        duration: kind.duration(),
        monitor_bounds: display,
        src_rect: src,
        dst_rect: if kind.is_genie() {
            ScreenRect::new(src.x + 250, display.bottom() - 60, 60, 40)
        } else {
            src
        },
        primary_tex: tex,
        secondary_tex: None,
        secondary_attached_at: None,
        backdrop_tex: None,
        backdrop_rect: ScreenRect::default(),
        glass_patch: None,
        activation: None,
        on_restore: None,
        restore_fired: false,
        restore_signal: None,
        restore_confirmed_at: None,
        restore_confirmed_frames: 0,
        restore_ended_at: None,
        provisional_close_until: None,
        glide: None,
        needs_close_cleanup: false,
        hold: None,
    }
}

fn play(r: &mut OverlayRenderer, at_most: Duration) {
    let until = Instant::now() + at_most;
    while r.has_active() && Instant::now() < until {
        let _ = r.render_frame(Instant::now());
        // SAFETY: Waits for the next composed frame.
        let _ = unsafe { DwmFlush() };
        pump();
    }
}

/// The overlay used to be shown over the Dock and tucked behind it right after: a frame composed
/// in between had no Dock.
#[test]
#[ignore = "draws on the second display"]
fn the_dock_is_never_under_an_animation_that_starts() {
    let Some((_, _, display)) = second_display() else { return };
    let src = ScreenRect::new(display.x + 160, display.y + 80, 600, 400);
    let dock_at = ScreenRect::new(src.x + 100, src.y + 300, 300, 60);
    let dock = colour_window(w!("MakoBlinkDock"), BLUE, dock_at);
    show(dock, true);
    let mut r = OverlayRenderer::new().expect("renderer");
    r.set_docks(vec![DockPlace {
        hwnd: dock.0 as isize,
        display,
        glass: ScreenRect::default(),
        capture: None,
    }]);
    let tex = picture(&r, MAGENTA);
    let (stop, ready) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let (overlay, dock_raw) = (r.overlay_hwnd().0 as isize, dock.0 as isize);
    let order = std::thread::spawn({
        let stop = Arc::clone(&stop);
        move || {
            let mut over = 0u32;
            while !stop.load(Ordering::Acquire) {
                // SAFETY: Plain reads of the z-order.
                unsafe {
                    let mut at = HWND(dock_raw as *mut _);
                    while let Ok(above) = GetWindow(at, GW_HWNDPREV) {
                        if above.0 as isize == overlay && IsWindowVisible(above).as_bool() {
                            over += 1;
                        }
                        at = above;
                    }
                }
            }
            over
        }
    });
    let screen = std::thread::spawn({
        let (stop, ready) = (Arc::clone(&stop), Arc::clone(&ready));
        move || record(vec![(dock_at.x + 150, dock_at.y + 30)], stop, ready)
    });
    while !ready.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(1));
    }
    std::thread::sleep(Duration::from_millis(60));
    let t0 = Instant::now();
    for _ in 0..60 {
        let a = anim(AnimKind::ScaleClose, 0x10, tex.clone(), display, src);
        assert!(r.present_frame_zero_and_flush(a).is_some());
        // SAFETY: Plain reads of the z-order.
        let behind = unsafe { GetWindow(dock, GW_HWNDNEXT) }.ok();
        assert_eq!(behind, Some(r.overlay_hwnd()), "not right behind the Dock");
        play(&mut r, Duration::from_secs(2));
    }
    stop.store(true, Ordering::Release);
    let over = order.join().unwrap();
    let seen = screen.join().unwrap();
    // The animation's picture is the only red there: other windows may come over the display.
    let (frames, gone) = seen
        .iter()
        .filter(|(t, _)| *t >= t0)
        .fold((0, 0), |(n, gone), (_, c)| (n + 1, gone + u32::from(c[0] >> 16 > 0x40)));
    r.cancel_all();
    // SAFETY: Test-owned window.
    let _ = unsafe { DestroyWindow(dock) };
    eprintln!("{frames} frames, {gone} without the Dock; seen over it {over} times");
    assert!(frames > 60, "the screen was not watched");
    assert_eq!((gone, over), (0, 0));
}

/// Whether the window of [`drawing_proc`] draws itself, or only its background.
static DRAWN: AtomicBool = AtomicBool::new(true);

unsafe extern "system" fn drawing_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    use windows::Win32::Graphics::Gdi::{BeginPaint, DeleteObject, EndPaint, FillRect, PAINTSTRUCT};
    if m != WM_PAINT {
        // SAFETY: Plain default handling.
        return unsafe { DefWindowProcW(h, m, w, l) };
    }
    // SAFETY: Paints the test's own window.
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(h, &raw mut ps);
        for stripe in 0..16 {
            let colour = match (DRAWN.load(Ordering::Acquire), stripe % 2) {
                (false, _) => 0x0040_4040,
                (true, 0) => 0x00FF_00FF,
                (true, _) => 0x00FF_0000,
            };
            let brush = CreateSolidBrush(COLORREF(colour));
            let r = windows::Win32::Foundation::RECT { left: stripe * 80, top: 0, right: stripe * 80 + 80, bottom: 2000 };
            FillRect(dc, &raw const r, brush);
            let _ = DeleteObject(brush.into());
        }
        let _ = EndPaint(h, &raw const ps);
    }
    LRESULT(0)
}

/// Brings a window back with `kind` while its app has only its background to show, until `slow`
/// after it is in front; with `asleep`, since before that. Returns what was wrong on the screen.
fn comes_back(kind: AnimKind, asleep: bool, slow: Duration) -> Vec<String> {
    let Some((_, _, display)) = second_display() else { return Vec::new() };
    let src = ScreenRect::new(display.x + 160, display.y + 80, 640, 400);
    let window = colour_window(w!("MakoBlinkSlow"), 0x0040_4040, src);
    let other = colour_window(w!("MakoBlinkOther"), GREEN, src);
    // SAFETY: The test's own window paints itself from here on.
    unsafe { SetWindowLongPtrW(window, GWLP_WNDPROC, drawing_proc as *const () as isize) };
    let redraw = move |drawn: bool| {
        DRAWN.store(drawn, Ordering::Release);
        // SAFETY: The test's own window.
        unsafe {
            let window = HWND(window.0);
            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(window), None, true);
            let _ = windows::Win32::Graphics::Gdi::UpdateWindow(window);
        }
    };
    let raw = window.0 as isize;
    let mut r = OverlayRenderer::new().expect("renderer");
    let winrt = create_winrt_d3d_device(&r.dcomp().dxgi_device().unwrap()).unwrap();
    let wake = Arc::new(WakeEvent::new().unwrap());
    let (mut cache, cached) = (SnapshotCache::default(), Default::default());
    let mut in_flight = Vec::new();

    // Its picture from when it was last in use.
    DRAWN.store(true, Ordering::Release);
    show(window, true);
    redraw(true);
    std::thread::sleep(Duration::from_millis(100));
    look_before_activation(raw, src, None, &winrt, &wake, &mut cache, &cached, &r);
    let from_before = cache.peek(raw).expect("a picture of the window").texture.clone();
    let activates = kind == AnimKind::ScaleActivate;
    if activates {
        show(other, true);
    } else {
        show(window, false);
    }
    if asleep {
        redraw(false);
    }
    std::thread::sleep(Duration::from_millis(60));

    let (stop, ready) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let screen = std::thread::spawn({
        let (stop, ready) = (Arc::clone(&stop), Arc::clone(&ready));
        move || record(vec![(src.x + 200, src.y + 200)], stop, ready)
    });
    while !ready.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(1));
    }
    let started = Instant::now();
    let mut shown_at = None;
    if activates {
        let look = look_before_activation(raw, src, None, &winrt, &wake, &mut cache, &cached, &r);
        let mut a = anim(kind, raw, cache.peek(raw).unwrap().texture.clone(), display, src);
        a.backdrop_tex = Some(picture(&r, GREEN));
        a.backdrop_rect = src;
        a.restore_fired = true;
        r.present_frame_zero_and_flush(a);
        follow_activation(raw, src, look, &mut in_flight, &mut r);
        show(other, false);
        redraw(false);
        shown_at = Some(Instant::now());
    } else {
        let mut a = anim(kind, raw, from_before, display, src);
        a.on_restore = Some(Box::new(move || {
            DRAWN.store(false, Ordering::Release);
            show(HWND(raw as *mut _), true);
        }));
        r.push_animation(a);
    }
    let until = Instant::now() + Duration::from_secs(4);
    while Instant::now() < until {
        pump();
        let now = Instant::now();
        poll_in_flight_captures(
            now, Duration::from_millis(8), &winrt, &wake, None, &mut in_flight, &mut None, &mut cache,
            &cached, &mut KnownWindowRegistry::new(0), &mut Default::default(), &mut r,
            &mut None, &mut false,
        );
        if r.has_active() {
            let report = r.render_frame(now);
            if !report.fired_restores.is_empty() {
                shown_at = Some(now);
            }
            for raw in report.confirmed_restores {
                schedule_live_secondary_capture(raw, src, Duration::ZERO, &winrt, &wake, &mut in_flight);
            }
        }
        if shown_at.is_some_and(|at| now - at > slow) && !DRAWN.load(Ordering::Acquire) {
            redraw(true);
        }
        // SAFETY: Waits for the next composed frame.
        let _ = unsafe { DwmFlush() };
        if !r.has_active() && in_flight.is_empty() && DRAWN.load(Ordering::Acquire) {
            break;
        }
    }
    let took = started.elapsed();
    std::thread::sleep(Duration::from_millis(100));
    stop.store(true, Ordering::Release);
    let seen = screen.join().unwrap();
    r.cancel_all();
    // SAFETY: Test-owned windows.
    unsafe {
        let _ = DestroyWindow(window);
        let _ = DestroyWindow(other);
    }
    // The point is magenta once the window is there, and stays so; its background is a dark grey.
    let mut whole = false;
    let (mut frames, mut wrong) = (0, Vec::new());
    for (t, c) in seen.iter().filter(|(t, _)| *t >= started) {
        let [_, red, green, blue] = c[0].to_be_bytes();
        let background = [red, green, blue].iter().all(|v| (0x30..0x58).contains(v));
        let left = whole && (red < 0xE0 || green > 0x20);
        whole |= red >= 0xF0 && green < 0x10;
        frames += 1;
        if background || left {
            wrong.push(format!("{}:{:06x}", (*t - started).as_millis(), c[0]));
        }
    }
    eprintln!("{kind:?} asleep={asleep} slow={slow:?}: {frames} frames, {} wrong, {took:.0?}", wrong.len());
    assert!(whole, "the window was not seen");
    wrong
}

/// An app that is slow to draw itself as it comes back shows only its background until then. The
/// animation used to melt into that, or leave it, and the window cut in after it.
#[test]
#[ignore = "draws on the second display"]
fn a_window_that_comes_back_undrawn_is_never_seen_so() {
    let _ro = crate::dwm_capture::RoGuard::new().unwrap();
    let _dq = crate::dwm_capture::DispatcherGuard::new().unwrap();
    let mut wrong = Vec::new();
    for slow in [0, 180, 700].map(Duration::from_millis) {
        for (kind, asleep) in [
            (AnimKind::GenieRestore, false),
            (AnimKind::ScaleActivate, false),
            (AnimKind::ScaleActivate, true),
        ] {
            let seen = comes_back(kind, asleep, slow);
            if !seen.is_empty() {
                wrong.push(format!("{kind:?} asleep={asleep} slow={slow:?}: {}", seen.join(" ")));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// How long the first frame of a window that comes forward waits for its picture: with the capture
/// begun as it is asked for, and begun while it was only chosen in the switcher.
#[test]
#[ignore = "live: two windows on the second display"]
fn a_window_chosen_before_comes_forward_sooner_live() {
    use super::ahead::Ahead;
    use super::capture::PendingWgcSession;
    let Some((_, _, display)) = second_display() else { return };
    let _ro = crate::dwm_capture::RoGuard::new().unwrap();
    let _dq = crate::dwm_capture::DispatcherGuard::new().unwrap();
    let src = ScreenRect::new(display.x + 160, display.y + 80, 640, 400);
    let window = colour_window(w!("MakoAheadChosen"), MAGENTA, src);
    let other = colour_window(w!("MakoAheadOther"), GREEN, src);
    let raw = window.0 as isize;
    let r = OverlayRenderer::new().expect("renderer");
    let winrt = create_winrt_d3d_device(&r.dcomp().dxgi_device().unwrap()).unwrap();
    let wake = Arc::new(WakeEvent::new().unwrap());
    let (mut cache, cached) = (SnapshotCache::default(), Default::default());
    show(window, true);
    show(other, true);
    let mut medians = Vec::new();
    for held in [None, Some(30u64), Some(120)] {
        let mut took = Vec::new();
        for _ in 0..12 {
            std::thread::sleep(Duration::from_millis(60));
            let mut ahead: Ahead<PendingWgcSession> = Ahead::default();
            if let Some(held) = held {
                let chosen = Instant::now();
                while chosen.elapsed() < Duration::from_millis(held) {
                    ahead.tend(Some(raw), |_| Some(PendingWgcSession::start_apart(&winrt, window, &wake)));
                    if let Some(session) = ahead.session() {
                        session.keep_newest();
                    }
                    pump();
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            let asked = Instant::now();
            let look = look_before_activation(
                raw, src, ahead.take(raw), &winrt, &wake, &mut cache, &cached, &r,
            );
            took.push(asked.elapsed().as_secs_f64() * 1e3);
            assert!(look.session.is_some(), "it is not followed");
        }
        took.sort_by(f64::total_cmp);
        eprintln!(
            "chosen {} before: median {:.1} ms, worst {:.1} ms",
            held.map_or("not".into(), |held| format!("{held} ms")), took[6], took[11]
        );
        medians.push(took[6]);
    }
    // SAFETY: Test-owned windows.
    unsafe {
        let _ = DestroyWindow(window);
        let _ = DestroyWindow(other);
    }
    assert!(medians[2] < medians[0] / 2.0, "{medians:?}");
}
