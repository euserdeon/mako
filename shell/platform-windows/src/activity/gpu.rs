//! Per-process `% GPU` and accumulated `GPU Time` telemetry via Windows PDH (`pdh.dll`).
//!
//! Dynamically loads `pdh.dll` so no extra crate feature is required and degrades gracefully to
//! `0.0` on headless hosts or VMs without WDDM GPU Engine performance counters.

use std::collections::{HashMap, HashSet};
use std::ffi::{CString, c_void};

use shell_core::activity::ProcessKey;
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::core::{PCSTR, PCWSTR, w};

const PDH_FMT_DOUBLE: u32 = 0x0000_0200;
const PDH_MORE_DATA: u32 = 0x8000_07D2;
const ERROR_SUCCESS_U32: u32 = 0;

type PdhHQuery = *mut c_void;
type PdhHCounter = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy)]
union PdhFmtValueUnion {
    long_value: i32,
    double_value: f64,
    large_value: i64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PdhFmtCounterValue {
    c_status: u32,
    value: PdhFmtValueUnion,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PdhFmtCounterValueItemW {
    sz_name: *const u16,
    fmt_value: PdhFmtCounterValue,
}

type PdhOpenQueryWFn = unsafe extern "system" fn(PCWSTR, usize, *mut PdhHQuery) -> u32;
type PdhAddEnglishCounterWFn =
    unsafe extern "system" fn(PdhHQuery, PCWSTR, usize, *mut PdhHCounter) -> u32;
type PdhCollectQueryDataFn = unsafe extern "system" fn(PdhHQuery) -> u32;
type PdhGetFormattedCounterArrayWFn = unsafe extern "system" fn(
    PdhHCounter,
    u32,
    *mut u32,
    *mut u32,
    *mut PdhFmtCounterValueItemW,
) -> u32;
type PdhCloseQueryFn = unsafe extern "system" fn(PdhHQuery) -> u32;

struct PdhApi {
    module: HMODULE,
    collect: PdhCollectQueryDataFn,
    get_array: PdhGetFormattedCounterArrayWFn,
    close: PdhCloseQueryFn,
    query: PdhHQuery,
    counter: PdhHCounter,
}

impl Drop for PdhApi {
    fn drop(&mut self) {
        // SAFETY: Closes owned PDH query handle and releases `pdh.dll` module refcount.
        unsafe {
            if !self.query.is_null() {
                let _ = (self.close)(self.query);
            }
            if !self.module.is_invalid() {
                let _ = FreeLibrary(self.module);
            }
        }
    }
}

fn load_symbol<T>(module: HMODULE, name: &str) -> Option<T> {
    let cname = CString::new(name).ok()?;
    // SAFETY: Caller specifies exact matching C ABI function pointer type `T`.
    unsafe {
        let proc = GetProcAddress(module, PCSTR(cname.as_ptr().cast()))?;
        Some(std::mem::transmute_copy(&proc))
    }
}

impl PdhApi {
    fn open() -> Option<Self> {
        // SAFETY: Loads system `pdh.dll` and initializes a GPU Engine wildcard counter query.
        let module = unsafe { LoadLibraryW(w!("pdh.dll")) }.ok()?;
        let open: PdhOpenQueryWFn = load_symbol(module, "PdhOpenQueryW")?;
        let add_eng: PdhAddEnglishCounterWFn = load_symbol(module, "PdhAddEnglishCounterW")?;
        let collect: PdhCollectQueryDataFn = load_symbol(module, "PdhCollectQueryData")?;
        let get_array: PdhGetFormattedCounterArrayWFn =
            load_symbol(module, "PdhGetFormattedCounterArrayW")?;
        let close: PdhCloseQueryFn = load_symbol(module, "PdhCloseQuery")?;

        let mut query: PdhHQuery = std::ptr::null_mut();
        if unsafe { open(PCWSTR::null(), 0, &mut query) } != ERROR_SUCCESS_U32 || query.is_null() {
            unsafe {
                let _ = FreeLibrary(module);
            }
            return None;
        }

        let mut counter: PdhHCounter = std::ptr::null_mut();
        let path = w!(r"\GPU Engine(*)\Utilization Percentage");
        if unsafe { add_eng(query, path, 0, &mut counter) } != ERROR_SUCCESS_U32
            || counter.is_null()
        {
            unsafe {
                let _ = close(query);
                let _ = FreeLibrary(module);
            }
            return None;
        }

        // Prime first collection (rate counters require two samples).
        let _ = unsafe { collect(query) };

        Some(Self {
            module,
            collect,
            get_array,
            close,
            query,
            counter,
        })
    }
}

/// Parses a PID out of a Windows GPU Engine PDH instance name such as
/// `pid_1234_luid_0x00000000_0x00012345_phys_0_eng_0_engtype_3D`.
pub(super) fn parse_gpu_engine_pid(instance: &str) -> Option<u32> {
    let rest = instance.strip_prefix("pid_")?;
    let end = rest.find('_').unwrap_or(rest.len());
    rest[..end].parse::<u32>().ok()
}

/// Stateful per-process GPU utilization & accumulated GPU time tracker.
pub(super) struct GpuSampler {
    api: Option<PdhApi>,
    buf: Vec<u8>,
    gpu_time_secs: HashMap<ProcessKey, f64>,
}

impl GpuSampler {
    pub(super) fn new() -> Self {
        Self {
            api: PdhApi::open(),
            buf: vec![0u8; 64 * 1024],
            gpu_time_secs: HashMap::with_capacity(128),
        }
    }

    /// Collects current per-PID `% GPU` (0..=100) across all active WDDM engines.
    pub(super) fn sample_per_pid(&mut self) -> HashMap<u32, f32> {
        let mut by_pid: HashMap<u32, f32> = HashMap::new();
        let Some(api) = &self.api else {
            return by_pid;
        };

        // SAFETY: Collects latest GPU engine counter snapshot.
        if unsafe { (api.collect)(api.query) } != ERROR_SUCCESS_U32 {
            return by_pid;
        }

        let mut buf_size = 0u32;
        let mut item_count = 0u32;
        // SAFETY: Probes required byte buffer size for the formatted counter array.
        let status = unsafe {
            (api.get_array)(
                api.counter,
                PDH_FMT_DOUBLE,
                &mut buf_size,
                &mut item_count,
                std::ptr::null_mut(),
            )
        };
        if status != PDH_MORE_DATA || buf_size == 0 || item_count == 0 {
            return by_pid;
        }

        let needed = (buf_size as usize).min(16 * 1024 * 1024);
        if self.buf.len() < needed {
            self.buf.resize(needed, 0);
        }
        let mut actual_size = self.buf.len() as u32;
        let mut actual_count = 0u32;
        // SAFETY: `self.buf` has at least `actual_size` writable bytes; PDH aligns items internally.
        let status = unsafe {
            (api.get_array)(
                api.counter,
                PDH_FMT_DOUBLE,
                &mut actual_size,
                &mut actual_count,
                self.buf.as_mut_ptr().cast::<PdhFmtCounterValueItemW>(),
            )
        };
        if status != ERROR_SUCCESS_U32 || actual_count == 0 {
            return by_pid;
        }

        let item_size = std::mem::size_of::<PdhFmtCounterValueItemW>();
        let max_items = self.buf.len() / item_size;
        let count = (actual_count as usize).min(max_items);

        // SAFETY: `count * item_size <= self.buf.len()`.
        let items = unsafe {
            std::slice::from_raw_parts(
                self.buf.as_ptr().cast::<PdhFmtCounterValueItemW>(),
                count,
            )
        };

        for item in items {
            if item.fmt_value.c_status != ERROR_SUCCESS_U32 || item.sz_name.is_null() {
                continue;
            }
            // SAFETY: PDH writes valid NUL-terminated UTF-16 strings inside `self.buf`.
            let name = unsafe { read_wide_bounded(item.sz_name, 256) };
            let Some(pid) = parse_gpu_engine_pid(&name) else {
                continue;
            };
            // SAFETY: `PDH_FMT_DOUBLE` initializes `double_value`.
            let val = unsafe { item.fmt_value.value.double_value };
            if val.is_finite() && val > 0.0 {
                let entry = by_pid.entry(pid).or_insert(0.0);
                // Sum across engine types (3D, Copy, Video Decode) clamped to 100%.
                *entry = (*entry + val as f32).clamp(0.0, 100.0);
            }
        }
        by_pid
    }

    /// Integrates accumulated GPU execution time for `key` over `dt_secs` and returns the total.
    pub(super) fn accumulate_time(&mut self, key: ProcessKey, gpu_pct: f32, dt_secs: f64) -> f64 {
        let entry = self.gpu_time_secs.entry(key).or_insert(0.0);
        if dt_secs > 0.0 && gpu_pct > 0.0 && gpu_pct.is_finite() {
            *entry += (f64::from(gpu_pct) / 100.0) * dt_secs;
        }
        *entry
    }

    pub(super) fn retain_alive(&mut self, alive: &HashSet<ProcessKey>) {
        self.gpu_time_secs.retain(|k, _| alive.contains(k));
    }
}

unsafe fn read_wide_bounded(ptr: *const u16, max_units: usize) -> String {
    let mut len = 0usize;
    while len < max_units {
        // SAFETY: Caller guarantees `ptr` points to a NUL-terminated UTF-16 string.
        if unsafe { *ptr.add(len) } == 0 {
            break;
        }
        len += 1;
    }
    // SAFETY: `ptr` is valid for `len` u16 elements.
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    String::from_utf16_lossy(slice)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pdh_gpu_engine_instance_names() {
        assert_eq!(
            parse_gpu_engine_pid("pid_4096_luid_0x00000000_0x00012345_phys_0_eng_0_engtype_3D"),
            Some(4096)
        );
        assert_eq!(parse_gpu_engine_pid("pid_12_engtype_Copy"), Some(12));
        assert_eq!(parse_gpu_engine_pid("_Total"), None);
        assert_eq!(parse_gpu_engine_pid("pid_abc_eng_0"), None);
    }

    #[test]
    fn gpu_sampler_accumulates_time_and_handles_missing_counters_safely() {
        let mut sampler = GpuSampler::new();
        let _ = sampler.sample_per_pid();
        let key = ProcessKey {
            pid: 99,
            create_time: 123,
        };
        let t1 = sampler.accumulate_time(key, 50.0, 2.0);
        assert!((t1 - 1.0).abs() < 0.01);
        let t2 = sampler.accumulate_time(key, 25.0, 4.0);
        assert!((t2 - 2.0).abs() < 0.01);
    }
}
