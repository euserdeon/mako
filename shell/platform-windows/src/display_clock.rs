//! The refresh of the display something is drawn on.
//!
//! DWM has one clock, the fastest display's: `DwmFlush` and swap chains run on it whichever
//! display they are on. On a slower one (60 Hz next to 120 Hz) that draws frames nobody sees, and
//! as the two refreshes drift past each other one frame is skipped here and two there, so a
//! steady motion goes 14, 5, 18 and 4 px. There, one frame is drawn for each of its own
//! refreshes instead.
//!
//! `DwmFlush` is no steady clock where DWM's is the display's own either: with an app busy
//! drawing it comes back late, by up to four refreshes that DWM did compose, or twice in one. The
//! display's refresh is waited for there too, and then for DWM to be done with it.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use shell_core::ScreenRect;
use windows::Win32::Foundation::{HANDLE, HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmFlush, DwmGetCompositionTimingInfo};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput};
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW, GetMonitorInfoW, HMONITOR,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW, MonitorFromPoint, MonitorFromRect,
};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::core::PCWSTR;

use crate::dwm_capture::WakeEvent;
use crate::glass_menu::HighResTimer;

/// Whether a display at `hz` needs a clock of its own next to DWM's: not for 59.94 against 60.
fn differs_from_dwm(hz: f64, dwm_hz: f64) -> bool {
    hz > 0.0 && dwm_hz > 0.0 && (hz / dwm_hz - 1.0).abs() > 0.05
}

/// The first refresh after `now`, of a display last seen refreshing at `last`. `None` once that
/// is too long ago to tell.
fn refresh_after(last: Instant, period: Duration, now: Instant) -> Option<Instant> {
    let since = now.saturating_duration_since(last);
    if period.is_zero() || since > period * 8 {
        return None;
    }
    let whole = since.as_nanos() / period.as_nanos();
    Some(last + period * (whole as u32 + 1))
}

fn dwm_hz() -> Option<f64> {
    let mut info = DWM_TIMING_INFO {
        cbSize: size_of::<DWM_TIMING_INFO>() as u32,
        ..Default::default()
    };
    // SAFETY: Read-only query into a sized local.
    unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut info) }.ok()?;
    let rate = info.rateRefresh;
    (rate.uiDenominator != 0).then(|| f64::from(rate.uiNumerator) / f64::from(rate.uiDenominator))
}

/// The refresh period of the display most of `rect` is on: 60 Hz's when Windows does not say.
pub(crate) fn display_period(rect: ScreenRect) -> Duration {
    let bounds = RECT {
        left: rect.x,
        top: rect.y,
        right: rect.right(),
        bottom: rect.bottom(),
    };
    // SAFETY: A pure query; `MONITOR_DEFAULTTONEAREST` always returns a display.
    let display = unsafe { MonitorFromRect(&bounds, MONITOR_DEFAULTTONEAREST) };
    Duration::from_secs_f64(1.0 / display_hz(display).unwrap_or(60.0))
}

fn display_hz(display: HMONITOR) -> Option<f64> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let mut mode = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // SAFETY: Read-only queries into sized locals; the device name is the one just read.
    let ok = unsafe {
        GetMonitorInfoW(display, (&raw mut info).cast::<MONITORINFO>()).as_bool()
            && EnumDisplaySettingsW(
                PCWSTR(info.szDevice.as_ptr()),
                ENUM_CURRENT_SETTINGS,
                &mut mode,
            )
            .as_bool()
    };
    (ok && (20..=1000).contains(&mode.dmDisplayFrequency))
        .then(|| f64::from(mode.dmDisplayFrequency))
}

/// The rate of a display that DWM's clock is not the one of.
fn own_rate(display: HMONITOR) -> Option<f64> {
    let hz = display_hz(display)?;
    differs_from_dwm(hz, dwm_hz()?).then_some(hz)
}

/// How long after a refresh of the display DWM's clock is the one of a frame is due. DWM puts
/// the screen together first: a frame that comes meanwhile is in it one time and not the next, and
/// a steady motion trembles. Of those handed over at 3.3 ms of 8.3 up to one in ten was never seen,
/// at half the refresh next to none (`pace_live_tests`).
fn after_dwm(period: Duration) -> Duration {
    period / 2
}

pub(crate) fn output_of(display: HMONITOR) -> Option<IDXGIOutput> {
    // SAFETY: Enumerates the adapters' outputs and copies their descriptions.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        (0..)
            .map_while(|index| factory.EnumAdapters(index).ok())
            .flat_map(|adapter| (0..).map_while(move |index| adapter.EnumOutputs(index).ok()))
            .find(|output| output.GetDesc().is_ok_and(|desc| desc.Monitor == display))
    }
}

/// The display `Refreshes` follows.
#[derive(Clone, Copy, PartialEq)]
struct Followed {
    display: isize,
    /// Its rate, if Windows says.
    hz: Option<f64>,
    /// DWM's clock is this display's.
    with_dwm: bool,
}

/// Waits for the refreshes of one display at a time.
#[derive(Default)]
pub(crate) struct Refreshes {
    followed: Option<Followed>,
    output: Option<IDXGIOutput>,
    /// Waits for DWM to be done with a refresh.
    settle: Option<HighResTimer>,
    last: Option<Instant>,
}

impl Refreshes {
    /// Follows `display` (an `HMONITOR`) as it is now.
    pub(crate) fn follow(&mut self, display: isize) {
        let handle = HMONITOR(display as *mut _);
        let hz = display_hz(handle);
        let with_dwm = hz
            .zip(dwm_hz())
            .is_none_or(|(hz, dwm_hz)| !differs_from_dwm(hz, dwm_hz));
        let followed = Some(Followed { display, hz, with_dwm });
        self.last = None;
        if self.followed != followed || (hz.is_some() && self.output.is_none()) {
            self.followed = followed;
            self.output = hz.and_then(|_| output_of(handle));
        }
        if with_dwm && self.settle.is_none() {
            self.settle = HighResTimer::new();
        }
    }

    /// How long the display shows a frame, if its refreshes can be waited for, and how long after
    /// one a frame is due.
    fn pace(&self) -> Option<(Duration, Duration)> {
        let followed = self.followed?;
        self.output.as_ref()?;
        let period = Duration::from_secs_f64(1.0 / followed.hz?);
        if !followed.with_dwm {
            return Some((period, Duration::ZERO));
        }
        // Without the timer, DWM's own clock is the one that comes after it.
        self.settle.as_ref().map(|_| (period, after_dwm(period)))
    }

    /// Returns at the next refresh.
    pub(crate) fn wait(&mut self) {
        if let Some((period, settle)) = self.pace() {
            // SAFETY: A plain blocking wait on this thread's own output.
            let waited = self
                .output
                .as_ref()
                .is_some_and(|output| unsafe { output.WaitForVBlank() }.is_ok());
            let now = Instant::now();
            // One that is off may return at once every time: DWM's clock paces those.
            let too_soon = self
                .last
                .is_some_and(|last| now.saturating_duration_since(last) < period / 4);
            if waited && !too_soon {
                self.last = Some(now);
                if !settle.is_zero()
                    && let Some(done) = self.settle.as_ref().and_then(|timer| timer.arm(settle))
                {
                    // SAFETY: This thread's own timer, armed just now; no longer than a refresh.
                    let _ = unsafe { WaitForSingleObject(done, period.as_millis() as u32 + 1) };
                }
                return;
            }
            if !waited {
                self.output = None;
            }
        }
        // SAFETY: Returns at DWM's next refresh.
        if unsafe { DwmFlush() }.is_err() {
            std::thread::sleep(Duration::from_millis(8));
        }
        self.last = Some(Instant::now());
    }
}

/// The refreshes of the display a point is on, waited for there. `DwmFlush` also waits for what
/// apps have still to draw: with one busy, as a page drawing while its window is dragged, it
/// comes back a refresh late, and what goes along with the pointer goes in steps of one and of two.
#[derive(Default)]
pub(crate) struct Vblank {
    display: isize,
    output: Option<IDXGIOutput>,
    last: Option<Instant>,
    /// The displays the point was on before, each with what its refreshes are waited on: found once,
    /// as finding it takes longer than a frame and the point may go from one to the other and back.
    known: Vec<(isize, Option<IDXGIOutput>)>,
}

impl Vblank {
    /// Returns at the next refresh of the display `at` is on: by `DwmFlush` where that cannot be
    /// waited for.
    pub(crate) fn wait(&mut self, at: POINT) {
        // SAFETY: A pure query; `MONITOR_DEFAULTTONEAREST` always returns a display.
        let display = unsafe { MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST) }.0 as isize;
        if display != self.display {
            let left = (self.display, self.output.take());
            self.known.retain(|(known, _)| *known != left.0);
            self.known.push(left);
            self.display = display;
            self.output = match self.known.iter().position(|(known, _)| *known == display) {
                Some(index) => self.known.swap_remove(index).1,
                None => output_of(HMONITOR(display as *mut _)),
            };
            self.last = None;
        }
        // SAFETY: A plain blocking wait on this thread's own output.
        let waited =
            self.output.as_ref().is_some_and(|output| unsafe { output.WaitForVBlank() }.is_ok());
        let now = Instant::now();
        // One that is off may return at once every time.
        let too_soon =
            self.last.is_some_and(|last| now.saturating_duration_since(last) < Duration::from_millis(2));
        if waited && !too_soon {
            self.last = Some(now);
            return;
        }
        if !waited {
            self.output = None;
        }
        // SAFETY: Returns at DWM's next refresh.
        if unsafe { DwmFlush() }.is_err() {
            std::thread::sleep(Duration::from_millis(8));
        }
        self.last = Some(Instant::now());
    }
}

#[derive(Default)]
struct ClockState {
    /// A refresh was asked for (`DisplayClock::arm`).
    armed: bool,
    stop: bool,
    last: Option<Instant>,
}

struct ClockShared {
    state: Mutex<ClockState>,
    wake: Condvar,
    tick: WakeEvent,
}

/// The clock of a display that DWM's is not (`DisplayClock::of`): an event for a loop to wait on
/// next to its messages. It runs only while it is asked for the next refresh.
pub(crate) struct DisplayClock {
    shared: Arc<ClockShared>,
    period: Duration,
}

impl DisplayClock {
    /// The clock of the display all of `rect` is on; `None` where DWM's is the one to follow.
    pub(crate) fn of(rect: ScreenRect) -> Option<Self> {
        let display = display_holding(rect)?;
        let period = Duration::from_secs_f64(1.0 / own_rate(HMONITOR(display as *mut _))?);
        let shared = Arc::new(ClockShared {
            state: Mutex::default(),
            wake: Condvar::new(),
            tick: WakeEvent::new().ok()?,
        });
        let thread = Arc::clone(&shared);
        // Never joined: it ends at the refresh after `stop`, which a display being turned off may
        // take its time to give.
        std::thread::Builder::new()
            .name("mako-display-clock".to_string())
            .stack_size(256 * 1024)
            .spawn(move || {
                // Made on this thread, which waits on it.
                let mut refreshes = Refreshes::default();
                refreshes.follow(display);
                run_clock(&thread, &mut refreshes);
            })
            .ok()?;
        Some(Self { shared, period })
    }

    /// Signalled at the refresh after `arm`.
    pub(crate) fn handle(&self) -> HANDLE {
        self.shared.tick.handle()
    }

    /// Asks for the next refresh.
    pub(crate) fn arm(&self) {
        if let Ok(mut state) = self.shared.state.lock()
            && !state.armed
        {
            state.armed = true;
            self.shared.wake.notify_one();
        }
    }

    /// When the display refreshes next after `now`, once the clock has seen it do so.
    pub(crate) fn next_after(&self, now: Instant) -> Option<Instant> {
        let last = self.shared.state.lock().ok()?.last?;
        refresh_after(last, self.period, now)
    }
}

impl Drop for DisplayClock {
    fn drop(&mut self) {
        if let Ok(mut state) = self.shared.state.lock() {
            state.stop = true;
            self.shared.wake.notify_one();
        }
    }
}

fn run_clock(shared: &ClockShared, refreshes: &mut Refreshes) {
    loop {
        {
            let Ok(state) = shared.state.lock() else {
                return;
            };
            let Ok(state) = shared
                .wake
                .wait_while(state, |state| !state.armed && !state.stop)
            else {
                return;
            };
            if state.stop {
                return;
            }
        }
        refreshes.wait();
        let Ok(mut state) = shared.state.lock() else {
            return;
        };
        state.armed = false;
        state.last = Some(Instant::now());
        drop(state);
        shared.tick.signal();
    }
}

/// The display all of `rect` is on, if it is on one.
pub(crate) fn display_holding(rect: ScreenRect) -> Option<isize> {
    let bounds = RECT {
        left: rect.x,
        top: rect.y,
        right: rect.right(),
        bottom: rect.bottom(),
    };
    // SAFETY: Plain lookup; the nearest display is always a valid one.
    let display = unsafe { MonitorFromRect(&bounds, MONITOR_DEFAULTTONEAREST) };
    let screen = crate::dpi::monitor_metrics_at(rect).screen_rect;
    let inside = !rect.is_empty()
        && rect.x >= screen.x
        && rect.y >= screen.y
        && rect.right() <= screen.right()
        && rect.bottom() <= screen.bottom();
    inside.then_some(display.0 as isize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_display_at_another_rate_has_a_clock_of_its_own() {
        assert!(differs_from_dwm(60.0, 120.0));
        assert!(differs_from_dwm(144.0, 120.0));
        assert!(!differs_from_dwm(120.0, 119.88));
        assert!(!differs_from_dwm(59.0, 59.94), "59 is how 59.94 reads");
        assert!(!differs_from_dwm(60.0, 0.0), "no telling");
    }

    #[test]
    fn a_frame_is_due_after_dwm_and_with_time_left_to_draw_it() {
        for hz in [60.0, 120.0, 144.0, 240.0] {
            let period = Duration::from_secs_f64(1.0 / hz);
            assert!(after_dwm(period) >= period * 9 / 20, "{hz}");
            assert!(period - after_dwm(period) >= period * 9 / 20, "{hz}");
        }
    }

    #[test]
    #[ignore = "live: waits on the first display's refreshes for 20 s, and shows nothing"]
    fn refreshes_keep_their_step_live() {
        // SAFETY: A pure query for the primary display.
        let display = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTONEAREST) };
        let period = Duration::from_secs_f64(1.0 / display_hz(display).unwrap());
        let mut refreshes = Refreshes::default();
        refreshes.follow(display.0 as isize);
        assert!(refreshes.pace().is_some());
        let mut last = None;
        let mut steps = Vec::new();
        let end = Instant::now() + Duration::from_secs(20);
        while Instant::now() < end {
            refreshes.wait();
            let now = Instant::now();
            if let Some(last) = last.replace(now) {
                steps.push(now - last);
            }
        }
        steps.sort();
        let at = |share: f64| steps[((steps.len() - 1) as f64 * share) as usize].as_secs_f64() * 1e3;
        let late = steps.iter().filter(|step| **step > period * 3 / 2).count();
        eprintln!(
            "{:.1} a second, p1 {:.2} p50 {:.2} p99 {:.2} most {:.2} ms, {late} late",
            steps.len() as f64 / 20.0, at(0.01), at(0.5), at(0.99), at(1.0)
        );
    }

    #[test]
    fn a_display_that_cannot_be_waited_for_goes_by_dwm() {
        let mut refreshes = Refreshes::default();
        assert!(refreshes.pace().is_none(), "none followed");
        refreshes.followed = Some(Followed { display: 1, hz: Some(120.0), with_dwm: true });
        assert!(refreshes.pace().is_none(), "no output of it");
    }

    #[test]
    fn the_next_refresh_keeps_the_displays_own_step() {
        let period = Duration::from_micros(16_667);
        let last = Instant::now();
        let after = |ms| refresh_after(last, period, last + Duration::from_millis(ms));
        assert_eq!(after(0), Some(last + period));
        assert_eq!(after(8), Some(last + period));
        assert_eq!(after(17), Some(last + period * 2));
        assert_eq!(after(40), Some(last + period * 3));
        assert_eq!(after(1000), None, "too long ago to count on");
    }
}
