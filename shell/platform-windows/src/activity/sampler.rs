//! Native Win32/NT process telemetry sampler, cached process metadata/icons, and process actions.
//!
//! Uses a single `NtQuerySystemInformation(SystemProcessInformation)` call per tick alongside
//! `GetSystemTimes` and `K32GetPerformanceInfo` / `GlobalMemoryStatusEx`, avoiding shell spawning
//! or process injection. Sampling pauses cleanly when the window is minimized (0% CPU/GPU at idle).

use std::collections::{HashMap, HashSet};
use std::ffi::{CString, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use shell_core::activity::{
    ActivitySnapshot, ProcessEntry, ProcessKey, ProcessKind, RefreshInterval, SystemSummary,
    compute_cpu_percent, compute_memory_pressure, compute_system_cpu_split,
};
use shell_core::{IconBitmap, activity_strings};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, FILETIME, GetLastError, HANDLE,
    HWND, LPARAM, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, GetObjectW, HGDIOBJ,
};
use windows::Win32::Security::{
    GetTokenInformation, LookupAccountSidW, SID_NAME_USE, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::SystemInformation::{
    GetNativeSystemInfo, GlobalMemoryStatusEx, IMAGE_FILE_MACHINE, IMAGE_FILE_MACHINE_AMD64,
    IMAGE_FILE_MACHINE_ARM64, IMAGE_FILE_MACHINE_I386, IMAGE_FILE_MACHINE_UNKNOWN,
    MEMORYSTATUSEX, SYSTEM_INFO,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetProcessTimes, GetSystemTimes, IsProcessCritical, IsWow64Process2, OpenProcess, OpenProcessToken,
    PROCESS_ACCESS_RIGHTS, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_TERMINATE,
    QueryFullProcessImageNameW, TerminateProcess,
};
use windows::Win32::UI::Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_SMALLICON, SHGetFileInfoW};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, EnumWindows, GetIconInfo, GetWindowThreadProcessId, HICON, ICONINFO,
    IsWindowVisible, PostMessageW, WM_CLOSE,
};
use windows::core::{BOOL, PCWSTR, PWSTR, w};

use crate::settings_window::SettingsWakeHandle;

use super::energy::{EnergyTracker, query_process_eco_qos};
use super::gpu::GpuSampler;
use super::network::NetworkSampler;

const SYSTEM_PROCESS_INFORMATION_CLASS: u32 = 5;
const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004u32 as i32;

/// Outcome of asking a process to quit or force-quitting it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum QuitOutcome {
    QuitSent,
    ForceClosed,
    Protected,
    AccessDenied,
    NotFound,
    NoWindow,
    Failed,
}

/// One message delivered from the background sampler to the Activity Monitor UI thread.
#[derive(Debug, Clone)]
pub(super) struct SamplerUpdate {
    pub snapshot: ActivitySnapshot,
    /// Newly extracted icons keyed by lowercase executable path.
    pub new_icons: Vec<(String, IconBitmap)>,
}

struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Closes owned Win32 kernel handle exactly once.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

struct OwnedIcon(HICON);
impl Drop for OwnedIcon {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Destroys HICON owned exclusively by this guard.
            let _ = unsafe { DestroyIcon(self.0) };
        }
    }
}

#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *const u16,
}

#[repr(C)]
struct ClientId {
    unique_process: usize,
    unique_thread: usize,
}

#[repr(C)]
struct SystemProcessInformation {
    next_entry_offset: u32,
    number_of_threads: u32,
    working_set_private_size: i64,
    hard_fault_count: u32,
    number_of_threads_high_watermark: u32,
    cycle_time: u64,
    create_time: i64,
    user_time: i64,
    kernel_time: i64,
    image_name: UnicodeString,
    base_priority: i32,
    unique_process_id: usize,
    inherited_from_unique_process_id: usize,
    handle_count: u32,
    session_id: u32,
    unique_process_key: usize,
    peak_virtual_size: usize,
    virtual_size: usize,
    page_fault_count: u32,
    peak_working_set_size: usize,
    working_set_size: usize,
    quota_peak_paged_pool_usage: usize,
    quota_paged_pool_usage: usize,
    quota_peak_non_paged_pool_usage: usize,
    quota_non_paged_pool_usage: usize,
    pagefile_usage: usize,
    peak_pagefile_usage: usize,
    private_page_count: usize,
    read_operation_count: i64,
    write_operation_count: i64,
    other_operation_count: i64,
    read_transfer_count: i64,
    write_transfer_count: i64,
    other_transfer_count: i64,
}

#[repr(C)]
struct SystemThreadInformation {
    kernel_time: i64,
    user_time: i64,
    create_time: i64,
    wait_time: u32,
    start_address: *const c_void,
    client_id: ClientId,
    priority: i32,
    base_priority: i32,
    context_switches: u32,
    thread_state: u32,
    wait_reason: u32,
}

#[repr(C)]
#[derive(Default)]
struct PerformanceInformation {
    cb: u32,
    commit_total: usize,
    commit_limit: usize,
    commit_peak: usize,
    physical_total: usize,
    physical_available: usize,
    system_cache: usize,
    kernel_total: usize,
    kernel_paged: usize,
    kernel_nonpaged: usize,
    page_size: usize,
    handle_count: u32,
    process_count: u32,
    thread_count: u32,
}

type NtQuerySystemInformationFn =
    unsafe extern "system" fn(u32, *mut c_void, u32, *mut u32) -> i32;
type K32GetPerformanceInfoFn = unsafe extern "system" fn(*mut PerformanceInformation, u32) -> i32;

fn load_nt_query_system_information() -> Option<NtQuerySystemInformationFn> {
    // SAFETY: `ntdll.dll` is always loaded in every Win32 process; symbol name is NUL-terminated.
    unsafe {
        let module = GetModuleHandleW(w!("ntdll.dll")).ok()?;
        let name = CString::new("NtQuerySystemInformation").ok()?;
        let proc = GetProcAddress(module, windows::core::PCSTR(name.as_ptr().cast()))?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            NtQuerySystemInformationFn,
        >(proc))
    }
}

fn load_k32_get_performance_info() -> Option<K32GetPerformanceInfoFn> {
    // SAFETY: `kernel32.dll` is always loaded in every Win32 process; symbol name is NUL-terminated.
    unsafe {
        let module = GetModuleHandleW(w!("kernel32.dll")).ok()?;
        let name = CString::new("K32GetPerformanceInfo").ok()?;
        let proc = GetProcAddress(module, windows::core::PCSTR(name.as_ptr().cast()))?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            K32GetPerformanceInfoFn,
        >(proc))
    }
}

fn filetime_to_u64(ft: FILETIME) -> u64 {
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

fn logical_cpu_count() -> u32 {
    let mut info = SYSTEM_INFO::default();
    // SAFETY: Writes into stack-allocated `SYSTEM_INFO`.
    unsafe { GetNativeSystemInfo(&mut info) };
    info.dwNumberOfProcessors.max(1)
}

fn query_current_user_name() -> String {
    // SAFETY: Queries the token of the current process.
    let mut token = HANDLE::default();
    let ok = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.is_ok();
    if !ok || token.is_invalid() {
        return std::env::var("USERNAME").unwrap_or_default();
    }
    let _guard = OwnedHandle(token);
    token_user_name(token).unwrap_or_else(|| std::env::var("USERNAME").unwrap_or_default())
}

fn token_user_name(token: HANDLE) -> Option<String> {
    let mut needed = 0u32;
    // SAFETY: First call queries required buffer size.
    let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut needed) };
    if needed == 0 || needed > 64 * 1024 {
        return None;
    }
    let mut buf = vec![0u8; needed as usize];
    // SAFETY: `buf` is at least `needed` bytes and properly writable.
    unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            needed,
            &mut needed,
        )
    }
    .ok()?;
    // SAFETY: `GetTokenInformation(TokenUser)` initializes a `TOKEN_USER` at offset 0.
    let user = unsafe { &*(buf.as_ptr().cast::<TOKEN_USER>()) };
    let sid = user.User.Sid;
    let mut name_len = 0u32;
    let mut domain_len = 0u32;
    let mut use_kind = SID_NAME_USE::default();
    // SAFETY: Queries required UTF-16 buffer lengths for the SID account name.
    let _ = unsafe {
        LookupAccountSidW(
            PCWSTR::null(),
            sid,
            None,
            &mut name_len,
            None,
            &mut domain_len,
            &mut use_kind,
        )
    };
    if name_len == 0 || name_len > 512 {
        return None;
    }
    let mut name = vec![0u16; name_len as usize];
    let mut domain = vec![0u16; domain_len.max(1) as usize];
    // SAFETY: Writes into `name` and `domain` with their exact capacities.
    unsafe {
        LookupAccountSidW(
            PCWSTR::null(),
            sid,
            Some(PWSTR(name.as_mut_ptr())),
            &mut name_len,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut domain_len,
            &mut use_kind,
        )
    }
    .ok()?;
    let end = name.iter().position(|&c| c == 0).unwrap_or(name_len as usize);
    Some(String::from_utf16_lossy(&name[..end]))
}

#[derive(Clone)]
struct CachedMeta {
    exe_path: Option<String>,
    user: String,
    kind: ProcessKind,
    is_current_user: bool,
    eco_qos: bool,
}

fn probe_process_meta(pid: u32, current_user_lower: &str) -> CachedMeta {
    if pid == 0 || pid == 4 {
        return CachedMeta {
            exe_path: None,
            user: "SYSTEM".to_string(),
            kind: ProcessKind::System,
            is_current_user: false,
            eco_qos: false,
        };
    }

    // SAFETY: Opens limited read-only handle to query image path, architecture, and user SID.
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
    else {
        return CachedMeta {
            exe_path: None,
            user: "SYSTEM".to_string(),
            kind: ProcessKind::System,
            is_current_user: false,
            eco_qos: false,
        };
    };
    let _guard = OwnedHandle(handle);

    let mut path_buf = [0u16; 1024];
    let mut path_len = path_buf.len() as u32;
    let exe_path =
        // SAFETY: `path_buf` is a writable UTF-16 buffer of `path_len` elements.
        if unsafe {
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR(path_buf.as_mut_ptr()),
                &mut path_len,
            )
        }
        .is_ok()
            && path_len > 0
        {
            Some(String::from_utf16_lossy(&path_buf[..path_len as usize]))
        } else {
            None
        };

    let mut proc_machine = IMAGE_FILE_MACHINE_UNKNOWN;
    let mut native_machine = IMAGE_FILE_MACHINE_UNKNOWN;
    let kind =
        // SAFETY: Writes machine architecture identifiers for `handle`.
        if unsafe { IsWow64Process2(handle, &mut proc_machine, Some(&mut native_machine)) }.is_ok()
        {
            classify_machine(proc_machine, native_machine)
        } else {
            ProcessKind::X64
        };

    let mut token = HANDLE::default();
    let user =
        // SAFETY: Requests `TOKEN_QUERY` on `handle`; closed via `OwnedHandle`.
        if unsafe { OpenProcessToken(handle, TOKEN_QUERY, &mut token) }.is_ok()
            && !token.is_invalid()
        {
            let _tok_guard = OwnedHandle(token);
            token_user_name(token).unwrap_or_else(|| "SYSTEM".to_string())
        } else {
            "SYSTEM".to_string()
        };

    let is_current_user =
        !current_user_lower.is_empty() && user.to_ascii_lowercase() == current_user_lower;
    let eco_qos = query_process_eco_qos(handle);

    CachedMeta {
        exe_path,
        user,
        kind,
        is_current_user,
        eco_qos,
    }
}

fn classify_machine(proc_machine: IMAGE_FILE_MACHINE, native: IMAGE_FILE_MACHINE) -> ProcessKind {
    let effective = if proc_machine == IMAGE_FILE_MACHINE_UNKNOWN {
        native
    } else {
        proc_machine
    };
    if effective == IMAGE_FILE_MACHINE_AMD64 {
        ProcessKind::X64
    } else if effective == IMAGE_FILE_MACHINE_ARM64 {
        ProcessKind::Arm64
    } else if effective == IMAGE_FILE_MACHINE_I386 {
        ProcessKind::X86
    } else {
        ProcessKind::Unknown
    }
}

/// Collects PIDs that own at least one visible top-level window (for the Windowed filter).
fn collect_windowed_pids() -> HashSet<u32> {
    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` points to the caller's stack `HashSet<u32>` for the duration of `EnumWindows`.
        unsafe {
            if IsWindowVisible(hwnd).as_bool() {
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                if pid != 0 {
                    let set = &mut *(lparam.0 as *mut HashSet<u32>);
                    set.insert(pid);
                }
            }
        }
        BOOL(1)
    }
    let mut set = HashSet::with_capacity(64);
    // SAFETY: `enum_cb` borrows `set` strictly during the synchronous `EnumWindows` call.
    let _ = unsafe { EnumWindows(Some(enum_cb), LPARAM((&mut set as *mut HashSet<u32>) as isize)) };
    set
}

/// Extracts a 16x16/small premultiplied-BGRA icon for an executable path via Shell.
fn extract_exe_icon(exe_path: &str) -> Option<IconBitmap> {
    let wide: Vec<u16> = Path::new(exe_path)
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut sfi = SHFILEINFOW::default();
    // SAFETY: `wide` is NUL-terminated UTF-16; `SHGetFileInfoW` fills `sfi.hIcon`.
    let res = unsafe {
        SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_SMALLICON,
        )
    };
    if res == 0 || sfi.hIcon.is_invalid() {
        return None;
    }
    let _icon_guard = OwnedIcon(sfi.hIcon);
    hicon_to_bitmap(sfi.hIcon)
}

fn hicon_to_bitmap(hicon: HICON) -> Option<IconBitmap> {
    let mut info = ICONINFO::default();
    // SAFETY: Reads icon bitmaps; both `hbmColor` and `hbmMask` are deleted before returning.
    unsafe { GetIconInfo(hicon, &mut info) }.ok()?;
    struct Cleanup(ICONINFO);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            unsafe {
                if !self.0.hbmColor.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(self.0.hbmColor.0));
                }
                if !self.0.hbmMask.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(self.0.hbmMask.0));
                }
            }
        }
    }
    let _cleanup = Cleanup(info);
    if info.hbmColor.is_invalid() {
        return None;
    }

    let mut bmp = BITMAP::default();
    // SAFETY: Queries dimensions of `hbmColor`.
    let got = unsafe {
        GetObjectW(
            HGDIOBJ(info.hbmColor.0),
            std::mem::size_of::<BITMAP>() as i32,
            Some((&mut bmp as *mut BITMAP).cast()),
        )
    };
    if got == 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 0 {
        return None;
    }
    let w = bmp.bmWidth as u32;
    let h = bmp.bmHeight as u32;
    if w > 64 || h > 64 {
        return None;
    }

    // SAFETY: Creates a memory DC for `GetDIBits` and deletes it before returning.
    let dc = unsafe { CreateCompatibleDC(None) };
    if dc.is_invalid() {
        return None;
    }
    struct DcGuard(windows::Win32::Graphics::Gdi::HDC);
    impl Drop for DcGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
    let _dc_guard = DcGuard(dc);

    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32), // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    // SAFETY: `pixels` holds `w * h * 4` bytes matching the 32bpp top-down `bmi`.
    let lines = unsafe {
        GetDIBits(
            dc,
            info.hbmColor,
            0,
            h,
            Some(pixels.as_mut_ptr().cast()),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    if lines == 0 {
        return None;
    }

    // Check if the icon has any non-zero alpha; legacy 32bpp icons sometimes leave alpha = 0.
    let (bgra_chunks, _) = pixels.as_chunks::<4>();
    let has_alpha = bgra_chunks.iter().any(|px| px[3] != 0);
    let mut bgra_premul = Vec::with_capacity((w * h) as usize);
    for px in bgra_chunks {
        let (b, g, r, raw_a) = (u32::from(px[0]), u32::from(px[1]), u32::from(px[2]), u32::from(px[3]));
        let a = if has_alpha {
            raw_a
        } else if r == 0 && g == 0 && b == 0 {
            0
        } else {
            255
        };
        let pr = (r * a + 127) / 255;
        let pg = (g * a + 127) / 255;
        let pb = (b * a + 127) / 255;
        bgra_premul.push((a << 24) | (pr << 16) | (pg << 8) | pb);
    }
    Some(IconBitmap::new(w, h, bgra_premul))
}

/// Previous per-process timing and I/O counters used to compute per-second deltas.
#[derive(Clone, Copy)]
struct PrevProcSample {
    cpu_100ns: u64,
    context_switches: u64,
    read_bytes: u64,
    write_bytes: u64,
    read_ops: u64,
    write_ops: u64,
}

#[derive(Default)]
struct ProcPassTotals {
    threads: u32,
    handles: u32,
    energy_impact_total: f32,
    disk_reads_in: u64,
    disk_writes_out: u64,
    disk_data_read: u64,
    disk_data_written: u64,
    disk_read_per_sec: u64,
    disk_write_per_sec: u64,
    disk_reads_ops_per_sec: u64,
    disk_writes_ops_per_sec: u64,
}

/// Stateful OS telemetry collector owned by the sampler worker thread.
struct OsSampler {
    nt_query: Option<NtQuerySystemInformationFn>,
    k32_perf: Option<K32GetPerformanceInfoFn>,
    logical_cpus: u32,
    current_user_lower: String,
    query_buf: Vec<u8>,
    prev_wall: Option<Instant>,
    prev_sys_times: Option<(u64, u64, u64)>,
    prev_procs: HashMap<ProcessKey, PrevProcSample>,
    meta_cache: HashMap<ProcessKey, CachedMeta>,
    extracted_icons: HashSet<String>,
    gpu: GpuSampler,
    net: NetworkSampler,
    energy: EnergyTracker,
}

impl OsSampler {
    fn new() -> Self {
        let current_user = query_current_user_name();
        Self {
            nt_query: load_nt_query_system_information(),
            k32_perf: load_k32_get_performance_info(),
            logical_cpus: logical_cpu_count(),
            current_user_lower: current_user.to_ascii_lowercase(),
            query_buf: vec![0u8; 512 * 1024],
            prev_wall: None,
            prev_sys_times: None,
            prev_procs: HashMap::with_capacity(512),
            meta_cache: HashMap::with_capacity(512),
            extracted_icons: HashSet::with_capacity(256),
            gpu: GpuSampler::new(),
            net: NetworkSampler::new(),
            energy: EnergyTracker::new(),
        }
    }

    fn sample(&mut self) -> SamplerUpdate {
        let now = Instant::now();
        let dt_secs = self
            .prev_wall
            .map(|prev| now.duration_since(prev).as_secs_f64())
            .unwrap_or(0.0);
        let delta_wall_100ns = (dt_secs * 10_000_000.0).round() as u64;
        self.prev_wall = Some(now);

        let (cpu_system_pct, cpu_user_pct, cpu_idle_pct) = self.sample_system_cpu();
        let windowed_pids = collect_windowed_pids();
        let gpu_by_pid = self.gpu.sample_per_pid();
        let (net_totals, net_by_pid) = self.net.sample(dt_secs);
        let battery = self.energy.battery_status();

        let (processes, totals, new_icons) = self.sample_processes(
            delta_wall_100ns,
            dt_secs,
            &windowed_pids,
            &gpu_by_pid,
            &net_by_pid,
        );
        let mem = self.sample_memory(processes.len() as u32, totals.threads, totals.handles);

        let summary = SystemSummary {
            cpu_system_pct,
            cpu_user_pct,
            cpu_idle_pct,
            total_threads: mem.total_threads,
            total_processes: mem.total_processes,
            total_handles: mem.total_handles,
            logical_cpus: self.logical_cpus,
            physical_memory_bytes: mem.physical_memory_bytes,
            memory_used_bytes: mem.memory_used_bytes,
            memory_cached_bytes: mem.memory_cached_bytes,
            swap_used_bytes: mem.swap_used_bytes,
            app_memory_bytes: mem.app_memory_bytes,
            wired_memory_bytes: mem.wired_memory_bytes,
            commit_total_bytes: mem.commit_total_bytes,
            commit_limit_bytes: mem.commit_limit_bytes,
            memory_pressure_pct: mem.memory_pressure_pct,
            energy_impact_total: totals.energy_impact_total,
            battery_present: battery.present,
            battery_percent: battery.present.then_some(battery.percent),
            battery_charging: battery.charging,
            battery_plugged_in: battery.ac_online,
            battery_remaining_secs: battery.remaining_secs,
            disk_reads_in: totals.disk_reads_in,
            disk_writes_out: totals.disk_writes_out,
            disk_data_read: totals.disk_data_read,
            disk_data_written: totals.disk_data_written,
            disk_read_per_sec: totals.disk_read_per_sec,
            disk_write_per_sec: totals.disk_write_per_sec,
            disk_reads_ops_per_sec: totals.disk_reads_ops_per_sec,
            disk_writes_ops_per_sec: totals.disk_writes_ops_per_sec,
            net_packets_in: net_totals.packets_in,
            net_packets_out: net_totals.packets_out,
            net_data_rcvd: net_totals.data_rcvd,
            net_data_sent: net_totals.data_sent,
            net_rcvd_per_sec: net_totals.rcvd_per_sec,
            net_sent_per_sec: net_totals.sent_per_sec,
            net_packets_in_per_sec: net_totals.packets_in_per_sec,
            net_packets_out_per_sec: net_totals.packets_out_per_sec,
            net_etw_active: net_totals.etw_active,
        };

        SamplerUpdate {
            snapshot: ActivitySnapshot { processes, summary },
            new_icons,
        }
    }

    fn sample_system_cpu(&mut self) -> (f32, f32, f32) {
        let (mut idle, mut kernel, mut user) =
            (FILETIME::default(), FILETIME::default(), FILETIME::default());
        // SAFETY: Writes into three stack-allocated `FILETIME` structs.
        let ok = unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }
            .is_ok();
        if !ok {
            return (0.0, 0.0, 100.0);
        }
        let cur = (
            filetime_to_u64(idle),
            filetime_to_u64(kernel),
            filetime_to_u64(user),
        );
        let split = if let Some(prev) = self.prev_sys_times {
            compute_system_cpu_split(
                cur.0.saturating_sub(prev.0),
                cur.1.saturating_sub(prev.1),
                cur.2.saturating_sub(prev.2),
            )
        } else {
            (0.0, 0.0, 100.0)
        };
        self.prev_sys_times = Some(cur);
        split
    }

    fn sample_memory(
        &self,
        fallback_procs: u32,
        fallback_threads: u32,
        fallback_handles: u32,
    ) -> SystemSummary {
        let mut status = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: `status.dwLength` is initialized to the exact struct size.
        let _ = unsafe { GlobalMemoryStatusEx(&mut status) };

        let mut perf = PerformanceInformation {
            cb: std::mem::size_of::<PerformanceInformation>() as u32,
            ..Default::default()
        };
        let has_perf = self.k32_perf.is_some_and(|f| {
            // SAFETY: `perf.cb` equals `size_of::<PerformanceInformation>()`.
            unsafe { f(&mut perf, perf.cb) != 0 }
        });

        let physical_total = if has_perf && perf.physical_total > 0 {
            (perf.physical_total as u64).saturating_mul(perf.page_size as u64)
        } else {
            status.ullTotalPhys
        };
        let physical_avail = if has_perf && perf.physical_total > 0 {
            (perf.physical_available as u64).saturating_mul(perf.page_size as u64)
        } else {
            status.ullAvailPhys
        };
        let memory_used = physical_total.saturating_sub(physical_avail);
        let page = perf.page_size as u64;
        let memory_cached = if has_perf {
            (perf.system_cache as u64).saturating_mul(page)
        } else {
            0
        };
        let wired_memory = if has_perf {
            (perf.kernel_total as u64).saturating_mul(page)
        } else {
            0
        };
        let commit_total = if has_perf {
            (perf.commit_total as u64).saturating_mul(page)
        } else {
            status.ullTotalPageFile.saturating_sub(status.ullAvailPageFile)
        };
        let commit_limit = if has_perf {
            (perf.commit_limit as u64).saturating_mul(page)
        } else {
            status.ullTotalPageFile
        };
        let swap_used = commit_total.saturating_sub(physical_total);
        let app_memory = memory_used.saturating_sub(wired_memory);
        let pressure =
            compute_memory_pressure(physical_total, memory_used, commit_total, commit_limit);

        SystemSummary {
            physical_memory_bytes: physical_total,
            memory_used_bytes: memory_used,
            memory_cached_bytes: memory_cached,
            swap_used_bytes: swap_used,
            app_memory_bytes: app_memory,
            wired_memory_bytes: wired_memory,
            commit_total_bytes: commit_total,
            commit_limit_bytes: commit_limit,
            memory_pressure_pct: pressure,
            total_processes: if has_perf && perf.process_count > 0 {
                perf.process_count
            } else {
                fallback_procs
            },
            total_threads: if has_perf && perf.thread_count > 0 {
                perf.thread_count
            } else {
                fallback_threads
            },
            total_handles: if has_perf && perf.handle_count > 0 {
                perf.handle_count
            } else {
                fallback_handles
            },
            ..SystemSummary::default()
        }
    }

    fn sample_processes(
        &mut self,
        delta_wall_100ns: u64,
        dt_secs: f64,
        windowed_pids: &HashSet<u32>,
        gpu_by_pid: &HashMap<u32, f32>,
        net_by_pid: &HashMap<u32, super::network::ProcessNetStats>,
    ) -> (Vec<ProcessEntry>, ProcPassTotals, Vec<(String, IconBitmap)>) {
        let Some(nt_query) = self.nt_query else {
            return (Vec::new(), ProcPassTotals::default(), Vec::new());
        };

        let mut returned = 0u32;
        for _ in 0..6 {
            // SAFETY: Calls `NtQuerySystemInformation(SystemProcessInformation)` into `query_buf`.
            let status = unsafe {
                nt_query(
                    SYSTEM_PROCESS_INFORMATION_CLASS,
                    self.query_buf.as_mut_ptr().cast(),
                    self.query_buf.len() as u32,
                    &mut returned,
                )
            };
            if status >= 0 {
                break;
            }
            if status == STATUS_INFO_LENGTH_MISMATCH {
                let next_len = (returned as usize)
                    .max(self.query_buf.len().saturating_mul(2))
                    .saturating_add(128 * 1024)
                    .min(64 * 1024 * 1024);
                self.query_buf.resize(next_len, 0);
            } else {
                return (Vec::new(), ProcPassTotals::default(), Vec::new());
            }
        }

        let buf_len = self.query_buf.len();
        let proc_size = std::mem::size_of::<SystemProcessInformation>();
        let thread_size = std::mem::size_of::<SystemThreadInformation>();

        let mut offset = 0usize;
        let mut processes = Vec::with_capacity(256);
        let mut next_prev = HashMap::with_capacity(256);
        let mut alive_keys = HashSet::with_capacity(256);
        let mut new_icons = Vec::new();
        let mut totals = ProcPassTotals::default();
        let idle_name = activity_strings().system_idle_process;

        while offset.saturating_add(proc_size) <= buf_len {
            // SAFETY: `offset + proc_size <= buf_len` and `NextEntryOffset` is 8-byte aligned by NT.
            let spi = unsafe {
                &*(self
                    .query_buf
                    .as_ptr()
                    .add(offset)
                    .cast::<SystemProcessInformation>())
            };

            let pid = spi.unique_process_id as u32;
            let parent_pid = spi.inherited_from_unique_process_id as u32;
            let create_time = spi.create_time.max(0) as u64;
            let key = ProcessKey { pid, create_time };
            alive_keys.insert(key);

            let name = if pid == 0 {
                idle_name.to_string()
            } else if !spi.image_name.buffer.is_null() && spi.image_name.length > 0 {
                let units = (spi.image_name.length as usize) / 2;
                // SAFETY: `spi.image_name.buffer` points into `self.query_buf` for `units` UTF-16 code units.
                let slice = unsafe { std::slice::from_raw_parts(spi.image_name.buffer, units) };
                String::from_utf16_lossy(slice)
            } else {
                format!("PID {pid}")
            };

            // Sum per-thread context switches (Windows equivalent of macOS wake-ups).
            let threads_offset = offset + proc_size;
            let thread_count = spi.number_of_threads as usize;
            let mut ctx_switches = 0u64;
            let threads_end = threads_offset.saturating_add(thread_count.saturating_mul(thread_size));
            if threads_end <= buf_len {
                for i in 0..thread_count {
                    // SAFETY: `threads_offset + (i + 1) * thread_size <= threads_end <= buf_len`.
                    let sti = unsafe {
                        &*(self
                            .query_buf
                            .as_ptr()
                            .add(threads_offset + i * thread_size)
                            .cast::<SystemThreadInformation>())
                    };
                    ctx_switches = ctx_switches.saturating_add(u64::from(sti.context_switches));
                }
            }

            let cpu_100ns =
                (spi.user_time.max(0) as u64).saturating_add(spi.kernel_time.max(0) as u64);
            let cpu_time_secs = cpu_100ns as f64 / 10_000_000.0;
            let read_bytes = spi.read_transfer_count.max(0) as u64;
            let write_bytes = spi.write_transfer_count.max(0) as u64;
            let read_ops = spi.read_operation_count.max(0) as u64;
            let write_ops = spi.write_operation_count.max(0) as u64;

            let (cpu_percent, wake_ups_per_sec, read_rate, write_rate, read_ops_s, write_ops_s) =
                if let Some(prev) = self.prev_procs.get(&key) {
                    let d_cpu = cpu_100ns.saturating_sub(prev.cpu_100ns);
                    let d_ctx = ctx_switches.saturating_sub(prev.context_switches);
                    let cpu = if pid == 0 {
                        0.0
                    } else {
                        compute_cpu_percent(d_cpu, delta_wall_100ns, self.logical_cpus)
                    };
                    if dt_secs > 0.05 {
                        let wakes = (d_ctx as f64 / dt_secs).round() as u64;
                        let r_rate =
                            (read_bytes.saturating_sub(prev.read_bytes) as f64 / dt_secs).round()
                                as u64;
                        let w_rate =
                            (write_bytes.saturating_sub(prev.write_bytes) as f64 / dt_secs).round()
                                as u64;
                        let ro_s =
                            (read_ops.saturating_sub(prev.read_ops) as f64 / dt_secs).round() as u64;
                        let wo_s =
                            (write_ops.saturating_sub(prev.write_ops) as f64 / dt_secs).round()
                                as u64;
                        (cpu, wakes, r_rate, w_rate, ro_s, wo_s)
                    } else {
                        (cpu, 0, 0, 0, 0, 0)
                    }
                } else {
                    (0.0, 0, 0, 0, 0, 0)
                };

            next_prev.insert(
                key,
                PrevProcSample {
                    cpu_100ns,
                    context_switches: ctx_switches,
                    read_bytes,
                    write_bytes,
                    read_ops,
                    write_ops,
                },
            );

            let meta = self
                .meta_cache
                .entry(key)
                .or_insert_with(|| probe_process_meta(pid, &self.current_user_lower))
                .clone();

            if let Some(ref exe) = meta.exe_path {
                let icon_key = exe.to_ascii_lowercase();
                if self.extracted_icons.insert(icon_key.clone())
                    && let Some(bmp) = extract_exe_icon(exe)
                {
                    new_icons.push((icon_key, bmp));
                }
            }

            let gpu_percent = gpu_by_pid.get(&pid).copied().unwrap_or(0.0);
            let gpu_time_secs = self.gpu.accumulate_time(key, gpu_percent, dt_secs);
            let has_window = windowed_pids.contains(&pid);
            let (energy_impact, avg_energy_impact) = if pid == 0 {
                (0.0, 0.0)
            } else {
                self.energy.evaluate(
                    key,
                    cpu_percent,
                    gpu_percent,
                    read_rate.saturating_add(write_rate),
                    wake_ups_per_sec,
                    meta.eco_qos,
                )
            };
            let net_stats = net_by_pid.get(&pid).copied().unwrap_or_default();

            let private_ws = spi.working_set_private_size.max(0) as u64;
            let total_ws = spi.working_set_size as u64;
            let shared_ws = total_ws.saturating_sub(private_ws);

            totals.threads = totals.threads.saturating_add(spi.number_of_threads);
            totals.handles = totals.handles.saturating_add(spi.handle_count);
            totals.energy_impact_total += energy_impact;
            totals.disk_reads_in = totals.disk_reads_in.saturating_add(read_ops);
            totals.disk_writes_out = totals.disk_writes_out.saturating_add(write_ops);
            totals.disk_data_read = totals.disk_data_read.saturating_add(read_bytes);
            totals.disk_data_written = totals.disk_data_written.saturating_add(write_bytes);
            totals.disk_read_per_sec = totals.disk_read_per_sec.saturating_add(read_rate);
            totals.disk_write_per_sec = totals.disk_write_per_sec.saturating_add(write_rate);
            totals.disk_reads_ops_per_sec = totals.disk_reads_ops_per_sec.saturating_add(read_ops_s);
            totals.disk_writes_ops_per_sec =
                totals.disk_writes_ops_per_sec.saturating_add(write_ops_s);

            processes.push(ProcessEntry {
                pid,
                parent_pid,
                create_time,
                name,
                exe_path: meta.exe_path,
                user: meta.user,
                kind: meta.kind,
                has_window,
                is_current_user: meta.is_current_user,
                cpu_percent,
                cpu_time_secs,
                gpu_percent,
                gpu_time_secs,
                energy_impact,
                avg_energy_impact,
                eco_qos: meta.eco_qos,
                threads: spi.number_of_threads,
                handles: spi.handle_count,
                wake_ups_per_sec,
                memory_private_bytes: private_ws,
                memory_commit_bytes: spi.pagefile_usage as u64,
                memory_shared_bytes: shared_ws,
                memory_peak_bytes: spi.peak_working_set_size as u64,
                read_bytes,
                write_bytes,
                read_bytes_per_sec: read_rate,
                write_bytes_per_sec: write_rate,
                io_ops: read_ops.saturating_add(write_ops),
                net_sent_bytes: net_stats.sent_bytes,
                net_rcvd_bytes: net_stats.rcvd_bytes,
                net_sent_per_sec: net_stats.sent_per_sec,
                net_rcvd_per_sec: net_stats.rcvd_per_sec,
                net_connections: net_stats.connections,
                base_priority: spi.base_priority,
                session_id: spi.session_id,
            });

            if spi.next_entry_offset == 0 {
                break;
            }
            offset = offset.saturating_add(spi.next_entry_offset as usize);
        }

        self.prev_procs = next_prev;
        self.meta_cache.retain(|k, _| alive_keys.contains(k));
        self.gpu.retain_alive(&alive_keys);
        self.energy.retain_alive(&alive_keys);
        (processes, totals, new_icons)
    }
}

struct SamplerControl {
    stopped: bool,
    paused: bool,
    interval: RefreshInterval,
    refresh_seq: u64,
}

/// Background worker that samples Windows processes on a configurable cadence and sleeps with 0%
/// CPU whenever paused (minimized window).
pub(super) struct ActivitySampler {
    control: Arc<(Mutex<SamplerControl>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl ActivitySampler {
    pub(super) fn start(
        interval: RefreshInterval,
        tx: Sender<SamplerUpdate>,
        wake: SettingsWakeHandle,
    ) -> Self {
        let control = Arc::new((
            Mutex::new(SamplerControl {
                stopped: false,
                paused: false,
                interval,
                refresh_seq: 0,
            }),
            Condvar::new(),
        ));
        let bg = Arc::clone(&control);
        let thread = thread::Builder::new()
            .name("mako-activity-sampler".into())
            .spawn(move || {
                let mut sampler = OsSampler::new();
                // Warm up CPU baseline so the first visible sample already has non-zero deltas.
                let initial = sampler.sample();
                let _ = tx.send(initial);
                wake.wake();
                thread::sleep(Duration::from_millis(220));

                let mut seen_seq = 0u64;
                loop {
                    {
                        let (lock, cv) = &*bg;
                        let mut ctrl = lock.lock().unwrap_or_else(|e| e.into_inner());
                        while ctrl.paused && !ctrl.stopped {
                            ctrl = cv.wait(ctrl).unwrap_or_else(|e| e.into_inner());
                        }
                        if ctrl.stopped {
                            break;
                        }
                    }

                    let update = sampler.sample();
                    if tx.send(update).is_err() {
                        break;
                    }
                    wake.wake();

                    let (lock, cv) = &*bg;
                    let mut ctrl = lock.lock().unwrap_or_else(|e| e.into_inner());
                    if ctrl.stopped {
                        break;
                    }
                    let wait = Duration::from_millis(ctrl.interval.millis());
                    let deadline = Instant::now() + wait;
                    while !ctrl.stopped && ctrl.refresh_seq == seen_seq {
                        if ctrl.paused {
                            ctrl = cv.wait(ctrl).unwrap_or_else(|e| e.into_inner());
                            break;
                        }
                        let now = Instant::now();
                        if now >= deadline {
                            break;
                        }
                        let (next, res) = cv
                            .wait_timeout(ctrl, deadline.saturating_duration_since(now))
                            .unwrap_or_else(|e| e.into_inner());
                        ctrl = next;
                        if res.timed_out() {
                            break;
                        }
                    }
                    seen_seq = ctrl.refresh_seq;
                    if ctrl.stopped {
                        break;
                    }
                }
            })
            .ok();

        Self { control, thread }
    }

    pub(super) fn set_interval(&self, interval: RefreshInterval) {
        let (lock, cv) = &*self.control;
        let mut ctrl = lock.lock().unwrap_or_else(|e| e.into_inner());
        if ctrl.interval != interval {
            ctrl.interval = interval;
            ctrl.refresh_seq = ctrl.refresh_seq.wrapping_add(1);
            cv.notify_all();
        }
    }

    pub(super) fn set_paused(&self, paused: bool) {
        let (lock, cv) = &*self.control;
        let mut ctrl = lock.lock().unwrap_or_else(|e| e.into_inner());
        if ctrl.paused != paused {
            ctrl.paused = paused;
            cv.notify_all();
        }
    }

    pub(super) fn refresh_now(&self) {
        let (lock, cv) = &*self.control;
        let mut ctrl = lock.lock().unwrap_or_else(|e| e.into_inner());
        ctrl.refresh_seq = ctrl.refresh_seq.wrapping_add(1);
        cv.notify_all();
    }
}

impl Drop for ActivitySampler {
    fn drop(&mut self) {
        {
            let (lock, cv) = &*self.control;
            let mut ctrl = lock.lock().unwrap_or_else(|e| e.into_inner());
            ctrl.stopped = true;
            cv.notify_all();
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

/// Opens the process of `key`, and only that one: its number may have gone to another since the
/// list was read. While the handle lives, Windows gives the number to nobody else.
fn open_exactly(
    key: ProcessKey,
    access: PROCESS_ACCESS_RIGHTS,
) -> Result<OwnedHandle, QuitOutcome> {
    if key.pid == 0 || key.pid == 4 {
        return Err(QuitOutcome::Protected);
    }
    // SAFETY: plain call; the handle is closed by `OwnedHandle`.
    let handle =
        match unsafe { OpenProcess(access | PROCESS_QUERY_LIMITED_INFORMATION, false, key.pid) } {
            Ok(handle) => OwnedHandle(handle),
            Err(_) => {
                let err = unsafe { GetLastError() };
                return Err(if err == ERROR_ACCESS_DENIED {
                    QuitOutcome::AccessDenied
                } else if err == ERROR_INVALID_PARAMETER {
                    QuitOutcome::NotFound
                } else {
                    QuitOutcome::Failed
                });
            }
        };
    let (mut born, mut exit, mut kernel, mut user) = Default::default();
    // SAFETY: the handle can be queried and all four are valid for writing.
    if unsafe { GetProcessTimes(handle.0, &mut born, &mut exit, &mut kernel, &mut user) }.is_err() {
        return Err(QuitOutcome::Failed);
    }
    let born: FILETIME = born;
    let born = (u64::from(born.dwHighDateTime) << 32) | u64::from(born.dwLowDateTime);
    if born != key.create_time {
        return Err(QuitOutcome::NotFound);
    }
    Ok(handle)
}

/// Whether Windows stops with a blue screen when this process ends.
fn is_critical(handle: &OwnedHandle) -> bool {
    let mut critical = BOOL(0);
    // SAFETY: the handle can be queried and `critical` is valid for writing. Unknown is critical.
    unsafe { IsProcessCritical(handle.0, &mut critical) }.is_err() || critical.as_bool()
}

/// Gracefully asks all top-level windows belonging to the process to close via `WM_CLOSE`.
pub(super) fn quit_process_graceful(key: ProcessKey) -> QuitOutcome {
    // Held until the messages are out, so that the number stays this process's.
    let _process = match open_exactly(key, PROCESS_ACCESS_RIGHTS(0)) {
        Ok(handle) => handle,
        Err(outcome) => return outcome,
    };
    let pid = key.pid;
    struct Target {
        pid: u32,
        sent: usize,
    }
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` points to the caller's stack `Target` during synchronous `EnumWindows`.
        unsafe {
            let target = &mut *(lparam.0 as *mut Target);
            let mut wpid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut wpid));
            if wpid == target.pid
                && IsWindowVisible(hwnd).as_bool()
                && PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)).is_ok()
            {
                target.sent += 1;
            }
        }
        BOOL(1)
    }
    let mut target = Target { pid, sent: 0 };
    // SAFETY: `cb` borrows `target` strictly during `EnumWindows`.
    let _ = unsafe { EnumWindows(Some(cb), LPARAM((&mut target as *mut Target) as isize)) };
    if target.sent > 0 {
        QuitOutcome::QuitSent
    } else {
        QuitOutcome::NoWindow
    }
}

/// Forcefully ends the process using `TerminateProcess`, except one Windows cannot live without.
pub(super) fn force_quit_process(key: ProcessKey) -> QuitOutcome {
    let handle = match open_exactly(key, PROCESS_TERMINATE) {
        Ok(handle) => handle,
        Err(outcome) => return outcome,
    };
    if is_critical(&handle) {
        return QuitOutcome::Protected;
    }
    // SAFETY: `handle.0` is a valid process handle opened with `PROCESS_TERMINATE`.
    match unsafe { TerminateProcess(handle.0, 1) } {
        Ok(()) => QuitOutcome::ForceClosed,
        Err(_) => {
            let err = unsafe { GetLastError() };
            if err == ERROR_ACCESS_DENIED {
                QuitOutcome::AccessDenied
            } else {
                QuitOutcome::Failed
            }
        }
    }
}

/// Opens Windows Explorer selecting the executable file on disk.
pub(super) fn reveal_process_in_explorer(exe_path: &str) {
    let _ = Command::new("explorer.exe")
        .arg(format!("/select,{exe_path}"))
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nt_struct_layouts_match_windows_64bit_abi() {
        #[cfg(target_pointer_width = "64")]
        {
            assert_eq!(std::mem::size_of::<SystemProcessInformation>(), 256);
            assert_eq!(std::mem::size_of::<SystemThreadInformation>(), 80);
            assert_eq!(std::mem::size_of::<PerformanceInformation>(), 104);
        }
    }

    #[test]
    fn sampler_reads_real_processes_and_summary_without_opening_windows() {
        let mut sampler = OsSampler::new();
        let update = sampler.sample();
        assert!(
            !update.snapshot.processes.is_empty(),
            "NtQuerySystemInformation must return running processes"
        );
        let my_pid = std::process::id();
        let self_proc = update
            .snapshot
            .processes
            .iter()
            .find(|p| p.pid == my_pid)
            .expect("current test process should be present");
        assert!(self_proc.threads >= 1);
        assert!(self_proc.memory_private_bytes > 0);
        assert!(update.snapshot.summary.physical_memory_bytes > 0);
        assert!(update.snapshot.summary.total_processes >= 1);
    }

    #[test]
    fn kernel_pseudo_processes_are_protected_from_quit() {
        for pid in [0, 4] {
            let key = ProcessKey { pid, create_time: 0 };
            assert_eq!(quit_process_graceful(key), QuitOutcome::Protected);
            assert_eq!(force_quit_process(key), QuitOutcome::Protected);
        }
    }

    /// A child of this test, with no window, stands for the program to end.
    #[test]
    fn only_the_process_that_was_asked_about_is_ended() {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut child = Command::new("ping.exe")
            .args(["-n", "60", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .expect("a child to end");
        let pid = child.id();
        let listed = OsSampler::new().sample().snapshot.processes;
        let key = listed.iter().find(|p| p.pid == pid).map(ProcessEntry::key);
        let outcome = key.map(|key| {
            let reused = ProcessKey { create_time: key.create_time - 1, ..key };
            let other = force_quit_process(reused);
            let alive = child.try_wait().ok().flatten().is_none();
            (other, alive, quit_process_graceful(key), force_quit_process(key))
        });
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(
            outcome,
            Some((QuitOutcome::NotFound, true, QuitOutcome::NoWindow, QuitOutcome::ForceClosed))
        );
    }
}
