//! The graphics device, one for all of a process that is shown by the same adapter.
//!
//! A device costs some 16 threads of the driver's, 550 handles and 16 MB, three times that once it
//! draws, however little that is. So the Docks, the panels, the island and what captures
//! the desktop for their glass share one, each on its own thread.
//!
//! Drawing is many calls in a row that mean something only together, so one thread does all of its
//! own before another begins: there is no way to the context but through a [`Turn`]. One is held for
//! a frame, never while something is waited for: what waits for the GPU, as the window animations do
//! to look at a picture, has a device of its own ([`Gpu::alone`]). So has `Alt+Tab`, which answers the
//! keyboard: with a game keeping the GPU busy, a turn of somebody else's lasted up to 300 ms.

use std::ops::Deref;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};


use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, WPARAM};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_10_0,
    D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_ASYNC_GETDATA_DONOTFLUSH, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
    D3D11CreateDevice, ID3D11Device, ID3D11Device4, ID3D11DeviceContext, ID3D11Multithread,
    ID3D11Predicate,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIAdapter, IDXGIDevice, IDXGIDevice1,
    IDXGIFactory1,
};
use windows::Win32::System::Threading::{
    CreateEventW, INFINITE, RegisterWaitForSingleObject, UnregisterWaitEx, WT_EXECUTEONLYONCE,
    WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{Interface, Result};

use crate::dock_glass::Program;
use crate::elevation::Owned;

/// Which adapter one is, for as long as Windows runs.
type AdapterId = (u32, i32);

struct Device {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    turns: ID3D11Multithread,
    /// How many turns whoever draws now has, one within another: only looked at within one.
    within: AtomicU32,
    /// Others draw with it too (`Gpu::shared`).
    by_many: bool,
    /// What is drawn with later (`Gpu::keep`).
    ahead: Mutex<Vec<Program>>,
}

// SAFETY: The device is free-threaded, and so is what hands out the turns. The context is reached
// only through a `Turn`, which one thread at a time has, or for a call that stands for itself.
unsafe impl Send for Device {}
// SAFETY: As above.
unsafe impl Sync for Device {}

/// A graphics device and the way to draw with it.
#[derive(Clone)]
pub(crate) struct Gpu(Arc<Device>);

static SHARED: Mutex<Vec<(AdapterId, Weak<Device>)>> = Mutex::new(Vec::new());

/// How often the graphics card is looked for once it was lost.
const LOOKS_EVERY: Duration = Duration::from_millis(500);
/// How many looks in a row are to find the same one: it comes and goes while its driver is installed.
const STEADY_AFTER: u32 = 6;
/// After so many looks it is not coming back, and there is only what there is.
const MOST_LOOKS: u32 = 240;

/// A turn waited for, or kept, as long as this is written down: whoever waited stood still.
const SLOW_TURN: Duration = Duration::from_millis(40);

impl Gpu {
    /// The one everybody draws with on `adapter`, or on the first there is.
    pub(crate) fn shared(adapter: Option<&IDXGIAdapter>) -> Option<Self> {
        let first = adapter.is_none().then(first_adapter).flatten();
        let Some(id) = adapter.or(first.as_ref()).and_then(adapter_id) else {
            return Self::make(adapter, true);
        };
        let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
        shared.retain(|(_, device)| device.strong_count() > 0);
        let there = shared
            .iter()
            .filter(|(of, _)| *of == id)
            .find_map(|(_, device)| device.upgrade().map(Self).filter(Self::works));
        there.or_else(|| {
            let made = Self::make(adapter, true)?;
            shared.push((id, Arc::downgrade(&made.0)));
            Some(made)
        })
    }

    /// One that nobody else draws with.
    pub(crate) fn alone(adapter: Option<&IDXGIAdapter>) -> Option<Self> {
        Self::make(adapter, false)
    }

    fn make(adapter: Option<&IDXGIAdapter>, by_many: bool) -> Option<Self> {
        let levels = [
            D3D_FEATURE_LEVEL_11_1,
            D3D_FEATURE_LEVEL_11_0,
            D3D_FEATURE_LEVEL_10_1,
            D3D_FEATURE_LEVEL_10_0,
        ];
        let kind =
            if adapter.is_some() { D3D_DRIVER_TYPE_UNKNOWN } else { D3D_DRIVER_TYPE_HARDWARE };
        let (mut device, mut context) = (None, None);
        // SAFETY: Creates a hardware BGRA-capable D3D11 device owned by this struct.
        unsafe {
            D3D11CreateDevice(
                adapter,
                kind,
                windows::Win32::Foundation::HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .ok()?;
        }
        let (device, context): (ID3D11Device, ID3D11DeviceContext) = (device?, context?);
        let turns: ID3D11Multithread = context.cast().ok()?;
        if let Ok(queue) = device.cast::<IDXGIDevice1>() {
            // SAFETY: Keep frame queue depth at 1 for minimal input-to-photon latency.
            let _ = unsafe { queue.SetMaximumFrameLatency(1) };
        }
        if by_many {
            // SAFETY: Has each call wait for whoever has its turn, those of Windows' own too, as
            // when it presents or captures.
            let _ = unsafe { turns.SetMultithreadProtected(true) };
        }
        Some(Self(Arc::new(Device { device, context, turns, within: AtomicU32::new(0), by_many, ahead: Mutex::default() })))
    }

    pub(crate) fn device(&self) -> &ID3D11Device {
        &self.0.device
    }

    /// Keeps `program`, made with this device, for as long as that lives. The display's driver turns
    /// a shader into its own code meanwhile, holding nobody up, and has it once that is drawn with.
    /// What it made for another device is of no use to one that was there before.
    pub(crate) fn keep(&self, program: Program) {
        self.0.ahead.lock().unwrap_or_else(PoisonError::into_inner).push(program);
    }

    /// The context, for whoever has a device to themselves (`Gpu::alone`).
    pub(crate) fn context_alone(&self) -> &ID3D11DeviceContext {
        // Not told by whether its calls wait for each other: Windows has them do so on any device
        // it captures with.
        debug_assert!(!self.0.by_many);
        &self.0.context
    }

    /// Waits until nobody else draws, and keeps it so until what it gives is dropped. It begins
    /// with nothing bound, whatever was drawn before. One taken within another is the same one.
    pub(crate) fn turn(&self) -> Turn<'_> {
        let asked = Instant::now();
        // SAFETY: Left in `Turn::drop`, on this same thread as it cannot leave it.
        unsafe { self.0.turns.Enter() };
        let came = Instant::now();
        if self.0.within.fetch_add(1, Ordering::Relaxed) == 0 {
            // SAFETY: Nobody else draws now.
            unsafe { self.0.context.ClearState() };
        }
        Turn { of: self, waited: came - asked, came, _here: std::marker::PhantomData }
    }

    /// What `query` found, once it is there: never waits, and is asked without a turn.
    pub(crate) fn answer(&self, query: &ID3D11Predicate) -> Result<Option<bool>> {
        let mut found = 0u32;
        // SAFETY: An occlusion predicate writes one four-byte BOOL. No image resource is mapped.
        let status = unsafe {
            (self.0.context.vtable().GetData)(
                self.0.context.as_raw(),
                query.as_raw(),
                (&raw mut found).cast(),
                size_of::<u32>() as u32,
                D3D11_ASYNC_GETDATA_DONOTFLUSH.0 as u32,
            )
        };
        if status.0 == 0 {
            return Ok(Some(found != 0));
        }
        status.ok()?;
        Ok(None)
    }

    /// Whether the driver still has it: one that was reset or updated takes its devices along.
    pub(crate) fn works(&self) -> bool {
        // SAFETY: Plain query of a live device.
        unsafe { self.0.device.GetDeviceRemovedReason() }.is_ok()
    }

    /// Calls `then` once the driver took this device away, as it does with all of them when it is
    /// updated or reset, and there is a graphics card to draw with again. It is told how long the
    /// device lasted from now. Windows says when: until then a thread sleeps, at no cost.
    pub(crate) fn when_lost(&self, then: impl FnOnce(Duration) + Send + 'static) {
        let (gpu, from) = (self.clone(), Instant::now());
        let watch = move || {
            let lost = match told_when_lost(gpu.device()) {
                Ok(lost) => lost,
                Err(err) => return crate::shell_diag(&format!("gpu: not told when it is lost: {err}")),
            };
            drop(gpu);
            // SAFETY: The event is this thread's own.
            unsafe { WaitForSingleObject(lost.0, INFINITE) };
            let lasted = from.elapsed();
            crate::shell_diag(&format!("gpu: lost after {} s", lasted.as_secs()));
            let mut card: Option<Gpu> = None;
            let there = || {
                let same = card.as_ref().is_some_and(Gpu::works);
                if !same {
                    card = real_card();
                }
                same
            };
            let back = steady(there, || std::thread::sleep(LOOKS_EVERY));
            crate::shell_diag(&format!(
                "gpu: {} after {} ms",
                if back { "back" } else { "not back" },
                (from.elapsed() - lasted).as_millis()
            ));
            then(lasted);
        };
        let _ = std::thread::Builder::new()
            .name("mako-gpu-lost".into())
            .stack_size(256 * 1024)
            .spawn(watch);
    }

    /// Has window `hwnd` told `msg` once the driver takes the device away, until what it gives is
    /// dropped: a window that draws nothing would not know, and what it showed is gone.
    pub(crate) fn tell_when_gone(&self, hwnd: HWND, msg: u32) -> Option<Gone> {
        let device: ID3D11Device4 = self.0.device.cast().ok()?;
        let whom = Box::new((hwnd.0 as isize, msg));
        // SAFETY: An event of our own, closed in `Gone::drop`.
        let event = unsafe { CreateEventW(None, true, false, None) }.ok()?;
        let mut gone = Gone { device, cookie: None, wait: None, event, whom };
        let mut wait = HANDLE::default();
        // SAFETY: `whom` is on the heap and outlives the wait, which ends in `Gone::drop`; so does
        // the event outlive both.
        unsafe {
            RegisterWaitForSingleObject(
                &mut wait,
                event,
                Some(tell_gone),
                Some((&raw const *gone.whom).cast()),
                INFINITE,
                WT_EXECUTEONLYONCE,
            )
            .ok()?;
            gone.wait = Some(wait);
            gone.cookie = Some(gone.device.RegisterDeviceRemovedEvent(event).ok()?);
        }
        Some(gone)
    }

    pub(crate) fn adapter(&self) -> Result<IDXGIAdapter> {
        // SAFETY: Plain query of a live device.
        unsafe { self.0.device.cast::<IDXGIDevice>()?.GetAdapter() }
    }
}


/// Waits for the driver to take a device away ([`Gpu::tell_when_gone`]). Nothing runs meanwhile.
pub(crate) struct Gone {
    device: ID3D11Device4,
    cookie: Option<u32>,
    wait: Option<HANDLE>,
    event: HANDLE,
    /// The window, and what it is told.
    whom: Box<(isize, u32)>,
}

impl Drop for Gone {
    fn drop(&mut self) {
        // SAFETY: What `tell_when_gone` made, each once. Nobody is told after `UnregisterWaitEx`,
        // which waits for one being told now: that only posts a message.
        unsafe {
            if let Some(cookie) = self.cookie {
                self.device.UnregisterDeviceRemoved(cookie);
            }
            if let Some(wait) = self.wait {
                let _ = UnregisterWaitEx(wait, Some(INVALID_HANDLE_VALUE));
            }
            let _ = CloseHandle(self.event);
        }
    }
}

/// The device is gone: its window is told, on a thread of Windows' own.
unsafe extern "system" fn tell_gone(whom: *mut core::ffi::c_void, _late: u8) {
    // SAFETY: `Gone::whom`, there for as long as the wait is.
    let (hwnd, msg) = unsafe { *whom.cast::<(isize, u32)>() };
    // SAFETY: Posting is for any thread; a window that is gone only refuses it.
    let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut core::ffi::c_void)), msg, WPARAM(0), LPARAM(0)) };
}

/// The context, for as long as it is this thread's to draw with.
pub(crate) struct Turn<'a> {
    of: &'a Gpu,
    waited: Duration,
    came: Instant,
    /// It ends on the thread it began on.
    _here: std::marker::PhantomData<*const ()>,
}

impl Deref for Turn<'_> {
    type Target = ID3D11DeviceContext;

    fn deref(&self) -> &ID3D11DeviceContext {
        &self.of.0.context
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.of.0.within.fetch_sub(1, Ordering::Relaxed);
        let kept = self.came.elapsed();
        // SAFETY: Entered in `Gpu::turn`, on this thread.
        unsafe { self.of.0.turns.Leave() };
        // Only now: nobody waits for the writing. One waited for that nobody kept was held by a call
        // of Windows' own.
        if self.of.0.by_many && self.waited.max(kept) >= SLOW_TURN {
            crate::shell_diag(&format!(
                "gpu: {} waited {} ms for its turn and kept it {} ms",
                std::thread::current().name().unwrap_or("a thread"),
                self.waited.as_millis(),
                kept.as_millis()
            ));
        }
    }
}

/// An event Windows signals once `device` is lost, or at once when it is already.
fn told_when_lost(device: &ID3D11Device) -> Result<Owned> {
    // SAFETY: An event of our own, closed with what is returned.
    let lost = Owned(unsafe { CreateEventW(None, true, false, None) }?);
    // SAFETY: A live event and a live device.
    unsafe { device.cast::<ID3D11Device4>()?.RegisterDeviceRemovedEvent(lost.0) }?;
    Ok(lost)
}

/// Whether `there` came to say yes `STEADY_AFTER` times in a row, with a `rest` before each look.
fn steady(mut there: impl FnMut() -> bool, mut rest: impl FnMut()) -> bool {
    let mut in_a_row = 0;
    (0..MOST_LOOKS).any(|_| {
        rest();
        in_a_row = if there() { in_a_row + 1 } else { 0 };
        in_a_row == STEADY_AFTER
    })
}

/// A device on a graphics card, not on what Windows draws with while there is none.
fn real_card() -> Option<Gpu> {
    // SAFETY: A factory of our own: one made before does not see the adapters that came since.
    let all: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ok()?;
    // SAFETY: As above.
    (0..).map_while(|at| unsafe { all.EnumAdapters1(at) }.ok()).find_map(|adapter| {
        // SAFETY: Reads the description of a live adapter.
        let about = unsafe { adapter.GetDesc1() }.ok()?;
        let real = about.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0;
        Gpu::alone(Some(&adapter.cast().ok()?)).filter(|_| real)
    })
}

/// The adapter a device is made on when none is named.
fn first_adapter() -> Option<IDXGIAdapter> {
    // SAFETY: A factory of our own, asked for its first adapter.
    unsafe { CreateDXGIFactory1::<IDXGIFactory1>().and_then(|all| all.EnumAdapters(0)) }.ok()
}

fn adapter_id(adapter: &IDXGIAdapter) -> Option<AdapterId> {
    // SAFETY: Reads the description of a live adapter.
    let about = unsafe { adapter.GetDesc() }.ok()?;
    Some((about.AdapterLuid.LowPart, about.AdapterLuid.HighPart))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    /// How many looks it took, or `None` when it gave up.
    fn looks_until_steady(there: impl Fn(u32) -> bool) -> Option<u32> {
        let (looks, rests) = (std::cell::Cell::new(0), std::cell::Cell::new(0));
        let look = || {
            looks.set(looks.get() + 1);
            assert_eq!(looks.get(), rests.get(), "it rests before each look");
            there(looks.get())
        };
        steady(look, || rests.set(rests.get() + 1)).then(|| looks.get())
    }

    #[test]
    fn a_card_that_comes_and_goes_is_waited_for_until_it_stays() {
        assert_eq!(looks_until_steady(|_| true), Some(STEADY_AFTER));
        // Gone again on the tenth look, as a driver is installed in more than one step.
        assert_eq!(looks_until_steady(|look| look > 7 && look != 10), Some(10 + STEADY_AFTER));
        assert_eq!(looks_until_steady(|_| false), None, "not for ever");
        assert_eq!(looks_until_steady(|look| look % STEADY_AFTER != 0), None);
    }

    /// A device drawn by the processor, lost in this process alone: no driver is touched.
    #[test]
    fn windows_tells_of_a_device_that_is_lost() {
        use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
        use windows::Win32::Graphics::Direct3D11on12::D3D11On12CreateDevice;
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_COMMAND_QUEUE_DESC, D3D12CreateDevice, ID3D12CommandQueue, ID3D12Device5,
        };
        use windows::Win32::Graphics::Dxgi::IDXGIFactory4;

        // SAFETY: Plain calls on objects of the test's own.
        unsafe {
            let all: IDXGIFactory4 = CreateDXGIFactory1().expect("a factory");
            let Ok(processor) = all.EnumWarpAdapter::<IDXGIAdapter>() else {
                return;
            };
            let mut under: Option<ID3D12Device5> = None;
            if D3D12CreateDevice(&processor, D3D_FEATURE_LEVEL_11_0, &mut under).is_err() {
                return;
            }
            let under = under.expect("a device");
            let queue: ID3D12CommandQueue =
                under.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).expect("a queue");
            let mut device = None;
            D3D11On12CreateDevice(
                &under,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT.0,
                None,
                Some(&[Some(queue.cast().expect("an object"))]),
                0,
                Some(&mut device),
                None,
                None,
            )
            .expect("a device on it");
            let device = device.expect("a device on it");
            let lost = told_when_lost(&device).expect("told");
            assert_eq!(WaitForSingleObject(lost.0, 20), WAIT_TIMEOUT, "nothing happened yet");
            under.RemoveDevice();
            assert_eq!(WaitForSingleObject(lost.0, 5000), WAIT_OBJECT_0);
            let late = told_when_lost(&device).expect("told");
            assert_eq!(WaitForSingleObject(late.0, 5000), WAIT_OBJECT_0, "gone before it was asked");
        }
    }

    #[test]
    fn everyone_shares_the_device_of_an_adapter_but_for_whoever_wants_one_alone() {
        let Some(first) = Gpu::shared(None) else {
            return;
        };
        let adapter = first.adapter().expect("the adapter it is on");
        let named = Gpu::shared(Some(&adapter)).expect("a device");
        let elsewhere = std::thread::spawn(|| Gpu::shared(None).expect("a device")).join();
        assert!(Arc::ptr_eq(&first.0, &named.0), "named or not, it is the same adapter");
        assert!(Arc::ptr_eq(&first.0, &elsewhere.expect("the thread went well").0));
        let alone = Gpu::alone(None).expect("a device");
        assert!(!Arc::ptr_eq(&first.0, &alone.0));
        assert_eq!(alone.context_alone(), &alone.0.context);
        // As Windows does once it captures with it.
        // SAFETY: A device of the test's own.
        let _ = unsafe { alone.0.turns.SetMultithreadProtected(true) };
        assert_eq!(alone.context_alone(), &alone.0.context);
    }

    #[test]
    fn nobody_draws_within_the_turn_of_another_and_each_begins_with_nothing_bound() {
        use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
        let Some(gpu) = Gpu::shared(None) else {
            return;
        };
        static MINE: AtomicBool = AtomicBool::new(false);
        let turn = gpu.turn();
        MINE.store(true, Ordering::SeqCst);
        // SAFETY: This thread's turn.
        unsafe { turn.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST) };
        let other = std::thread::spawn({
            let gpu = gpu.clone();
            move || {
                let turn = gpu.turn();
                assert!(!MINE.load(Ordering::SeqCst), "it waited");
                // SAFETY: This thread's turn.
                let left = unsafe { turn.IAGetPrimitiveTopology() };
                assert_ne!(left, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, "nothing was left behind");
            }
        });
        std::thread::sleep(Duration::from_millis(30));
        {
            // One within it ends without ending it, nor what it had set.
            let within = gpu.turn();
            // SAFETY: This thread's turn.
            let kept = unsafe { within.IAGetPrimitiveTopology() };
            assert_eq!(kept, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        }
        std::thread::sleep(Duration::from_millis(30));
        MINE.store(false, Ordering::SeqCst);
        drop(turn);
        other.join().expect("the other had its turn after");
    }
}
