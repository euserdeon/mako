//! Global network counters (`GetIfTable2`), per-process TCP/UDP connection counts
//! (`GetExtendedTcpTable` / `GetExtendedUdpTable`), and optional elevated ETW per-process byte
//! tracking via a dedicated `Microsoft-Windows-Kernel-Network` session.

use std::collections::HashMap;
use std::ffi::{CString, c_void};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, FreeLibrary, HMODULE, NO_ERROR};
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetExtendedTcpTable, GetExtendedUdpTable, GetIfTable2, MIB_IF_TABLE2,
    MIB_TCP6TABLE_OWNER_PID, MIB_TCPTABLE_OWNER_PID, MIB_UDP6TABLE_OWNER_PID,
    MIB_UDPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_ALL, UDP_TABLE_OWNER_PID,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::core::{GUID, PCSTR, PCWSTR, w};

use crate::elevation::is_elevated;

const IF_TYPE_SOFTWARE_LOOPBACK: u32 = 24;
const IF_TYPE_TUNNEL: u32 = 131;

/// Global network summary snapshot for one tick.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct NetworkTotals {
    pub packets_in: u64,
    pub packets_out: u64,
    pub data_rcvd: u64,
    pub data_sent: u64,
    pub rcvd_per_sec: u64,
    pub sent_per_sec: u64,
    pub packets_in_per_sec: u64,
    pub packets_out_per_sec: u64,
    pub etw_active: bool,
}

/// Per-process network metrics for one tick.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ProcessNetStats {
    pub sent_bytes: u64,
    pub rcvd_bytes: u64,
    pub sent_per_sec: u64,
    pub rcvd_per_sec: u64,
    pub connections: u32,
}

/// Queries global interface counters via `GetIfTable2`, excluding loopback/tunnel/down adapters.
fn query_global_if_totals() -> Option<(u64, u64, u64, u64)> {
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    // SAFETY: `GetIfTable2` allocates a `MIB_IF_TABLE2` freed via `FreeMibTable`.
    if unsafe { GetIfTable2(&mut table) }.0 != 0 || table.is_null() {
        return None;
    }
    struct Guard(*mut MIB_IF_TABLE2);
    impl Drop for Guard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: Frees table returned by `GetIfTable2`.
                unsafe { FreeMibTable(self.0.cast()) };
            }
        }
    }
    let _guard = Guard(table);

    let (mut pkts_in, mut pkts_out, mut bytes_in, mut bytes_out) = (0u64, 0u64, 0u64, 0u64);
    // SAFETY: `table` is valid and `NumEntries` rows start at `(*table).Table`.
    unsafe {
        let count = (*table).NumEntries as usize;
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), count);
        for row in rows {
            if row.OperStatus != IfOperStatusUp {
                continue;
            }
            if row.Type == IF_TYPE_SOFTWARE_LOOPBACK || row.Type == IF_TYPE_TUNNEL {
                continue;
            }
            // Only the adapters themselves (`HardwareInterface`, the first bit). Windows lists every
            // filter bound to one as an interface with the same counters, and what a VPN or a
            // virtual switch carries goes out through an adapter too: each would count again.
            if row.InterfaceAndOperStatusFlags._bitfield & 0x01 == 0 {
                continue;
            }
            bytes_in = bytes_in.saturating_add(row.InOctets);
            bytes_out = bytes_out.saturating_add(row.OutOctets);
            pkts_in = pkts_in
                .saturating_add(row.InUcastPkts)
                .saturating_add(row.InNUcastPkts);
            pkts_out = pkts_out
                .saturating_add(row.OutUcastPkts)
                .saturating_add(row.OutNUcastPkts);
        }
    }
    Some((pkts_in, pkts_out, bytes_in, bytes_out))
}

/// Counts live IPv4 & IPv6 TCP and UDP endpoints owned by each PID (no Administrator required).
fn collect_connections_per_pid() -> HashMap<u32, u32> {
    let mut counts: HashMap<u32, u32> = HashMap::with_capacity(64);
    count_tcp_table(AF_INET.0 as u32, &mut counts);
    count_tcp_table(AF_INET6.0 as u32, &mut counts);
    count_udp_table(AF_INET.0 as u32, &mut counts);
    count_udp_table(AF_INET6.0 as u32, &mut counts);
    counts
}

fn count_tcp_table(family: u32, counts: &mut HashMap<u32, u32>) {
    let mut size = 0u32;
    // SAFETY: First call queries required buffer size.
    let status = unsafe {
        GetExtendedTcpTable(None, &mut size, false, family, TCP_TABLE_OWNER_PID_ALL, 0)
    };
    if status != ERROR_INSUFFICIENT_BUFFER.0 || size == 0 || size > 16 * 1024 * 1024 {
        return;
    }
    let mut buf = vec![0u8; size as usize + 4096];
    let mut cap = buf.len() as u32;
    // SAFETY: `buf` is writable for `cap` bytes.
    let status = unsafe {
        GetExtendedTcpTable(
            Some(buf.as_mut_ptr().cast()),
            &mut cap,
            false,
            family,
            TCP_TABLE_OWNER_PID_ALL,
            0,
        )
    };
    if status != NO_ERROR.0 {
        return;
    }

    if family == AF_INET.0 as u32 {
        if buf.len() < std::mem::size_of::<MIB_TCPTABLE_OWNER_PID>() {
            return;
        }
        // SAFETY: `buf` holds a valid `MIB_TCPTABLE_OWNER_PID`.
        unsafe {
            let tbl = &*(buf.as_ptr().cast::<MIB_TCPTABLE_OWNER_PID>());
            let n = (tbl.dwNumEntries as usize).min(
                (buf.len() - std::mem::offset_of!(MIB_TCPTABLE_OWNER_PID, table))
                    / std::mem::size_of_val(&tbl.table[0]),
            );
            let rows = std::slice::from_raw_parts(tbl.table.as_ptr(), n);
            for row in rows {
                *counts.entry(row.dwOwningPid).or_insert(0) += 1;
            }
        }
    } else if buf.len() >= std::mem::size_of::<MIB_TCP6TABLE_OWNER_PID>() {
        // SAFETY: `buf` holds a valid `MIB_TCP6TABLE_OWNER_PID`.
        unsafe {
            let tbl = &*(buf.as_ptr().cast::<MIB_TCP6TABLE_OWNER_PID>());
            let n = (tbl.dwNumEntries as usize).min(
                (buf.len() - std::mem::offset_of!(MIB_TCP6TABLE_OWNER_PID, table))
                    / std::mem::size_of_val(&tbl.table[0]),
            );
            let rows = std::slice::from_raw_parts(tbl.table.as_ptr(), n);
            for row in rows {
                *counts.entry(row.dwOwningPid).or_insert(0) += 1;
            }
        }
    }
}

fn count_udp_table(family: u32, counts: &mut HashMap<u32, u32>) {
    let mut size = 0u32;
    // SAFETY: First call queries required buffer size.
    let status = unsafe {
        GetExtendedUdpTable(None, &mut size, false, family, UDP_TABLE_OWNER_PID, 0)
    };
    if status != ERROR_INSUFFICIENT_BUFFER.0 || size == 0 || size > 16 * 1024 * 1024 {
        return;
    }
    let mut buf = vec![0u8; size as usize + 4096];
    let mut cap = buf.len() as u32;
    // SAFETY: `buf` is writable for `cap` bytes.
    let status = unsafe {
        GetExtendedUdpTable(
            Some(buf.as_mut_ptr().cast()),
            &mut cap,
            false,
            family,
            UDP_TABLE_OWNER_PID,
            0,
        )
    };
    if status != NO_ERROR.0 {
        return;
    }

    if family == AF_INET.0 as u32 {
        if buf.len() < std::mem::size_of::<MIB_UDPTABLE_OWNER_PID>() {
            return;
        }
        // SAFETY: `buf` holds a valid `MIB_UDPTABLE_OWNER_PID`.
        unsafe {
            let tbl = &*(buf.as_ptr().cast::<MIB_UDPTABLE_OWNER_PID>());
            let n = (tbl.dwNumEntries as usize).min(
                (buf.len() - std::mem::offset_of!(MIB_UDPTABLE_OWNER_PID, table))
                    / std::mem::size_of_val(&tbl.table[0]),
            );
            let rows = std::slice::from_raw_parts(tbl.table.as_ptr(), n);
            for row in rows {
                *counts.entry(row.dwOwningPid).or_insert(0) += 1;
            }
        }
    } else if buf.len() >= std::mem::size_of::<MIB_UDP6TABLE_OWNER_PID>() {
        // SAFETY: `buf` holds a valid `MIB_UDP6TABLE_OWNER_PID`.
        unsafe {
            let tbl = &*(buf.as_ptr().cast::<MIB_UDP6TABLE_OWNER_PID>());
            let n = (tbl.dwNumEntries as usize).min(
                (buf.len() - std::mem::offset_of!(MIB_UDP6TABLE_OWNER_PID, table))
                    / std::mem::size_of_val(&tbl.table[0]),
            );
            let rows = std::slice::from_raw_parts(tbl.table.as_ptr(), n);
            for row in rows {
                *counts.entry(row.dwOwningPid).or_insert(0) += 1;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Optional elevated ETW per-process TCP/UDP byte tracker
// ---------------------------------------------------------------------------
// Uses a dedicated named session ("MakoActivityNetTrace") subscribing only to
// `Microsoft-Windows-Kernel-Network` ({7dd42a49-5329-4832-8dfd-43d979153a88})
// so it never collides with NT Kernel Logger / Task Manager / Resource Monitor.

const KERNEL_NETWORK_PROVIDER: GUID = GUID::from_u128(0x7dd42a49_5329_4832_8dfd_43d979153a88);
const WNODE_FLAG_TRACED_GUID: u32 = 0x0002_0000;
const EVENT_TRACE_REAL_TIME_MODE: u32 = 0x0000_0100;
const EVENT_TRACE_CONTROL_STOP: u32 = 1;
const EVENT_CONTROL_CODE_ENABLE_PROVIDER: u32 = 1;
const PROCESS_TRACE_MODE_REAL_TIME: u32 = 0x0000_0100;
const PROCESS_TRACE_MODE_EVENT_RECORD: u32 = 0x1000_0000;
const INVALID_PROCESSTRACE_HANDLE: u64 = u64::MAX;

#[repr(C)]
#[derive(Default)]
struct WnodeHeader {
    buffer_size: u32,
    provider_id: u32,
    historical_context: u64,
    time_stamp: i64,
    guid: GUID,
    client_context: u32,
    flags: u32,
}

#[repr(C)]
#[derive(Default)]
struct EventTraceProperties {
    wnode: WnodeHeader,
    buffer_size: u32,
    minimum_buffers: u32,
    maximum_buffers: u32,
    maximum_file_size: u32,
    log_file_mode: u32,
    flush_timer: u32,
    enable_flags: u32,
    age_limit: i32,
    number_of_buffers: u32,
    free_buffers: u32,
    events_lost: u32,
    buffers_written: u32,
    log_buffers_lost: u32,
    real_time_buffers_lost: u32,
    logger_thread_id: *mut c_void,
    log_file_name_offset: u32,
    logger_name_offset: u32,
}

#[repr(C)]
struct EventDescriptor {
    id: u16,
    version: u8,
    channel: u8,
    level: u8,
    opcode: u8,
    task: u16,
    keyword: u64,
}

#[repr(C)]
struct EventHeader {
    size: u16,
    header_type: u16,
    flags: u16,
    event_property: u16,
    thread_id: u32,
    process_id: u32,
    time_stamp: i64,
    provider_id: GUID,
    event_descriptor: EventDescriptor,
    kernel_time: u32,
    user_time: u32,
    activity_id: GUID,
}

#[repr(C)]
struct EventRecord {
    event_header: EventHeader,
    buffer_context: [u8; 4],
    extended_data_count: u16,
    user_data_length: u16,
    extended_data: *mut c_void,
    user_data: *const u8,
    user_context: *mut c_void,
}

#[repr(C)]
struct EventTraceLogfileW {
    log_file_name: *const u16,
    logger_name: *const u16,
    current_time: i64,
    buffers_read: u32,
    process_trace_mode: u32,
    current_event: [u64; 11], // EVENT_TRACE, 88 bytes (x64)
    logfile_header: [u64; 35], // TRACE_LOGFILE_HEADER, 280 bytes (x64)
    buffer_callback: *const c_void,
    buffer_size: u32,
    filled: u32,
    events_lost: u32,
    event_record_callback: Option<unsafe extern "system" fn(*mut EventRecord)>,
    is_kernel_trace: u32,
    context: *mut c_void,
}

type StartTraceWFn =
    unsafe extern "system" fn(*mut u64, PCWSTR, *mut EventTraceProperties) -> u32;
type ControlTraceWFn =
    unsafe extern "system" fn(u64, PCWSTR, *mut EventTraceProperties, u32) -> u32;
type EnableTraceEx2Fn = unsafe extern "system" fn(
    u64,
    *const GUID,
    u32,
    u8,
    u64,
    u64,
    u32,
    *const c_void,
) -> u32;
type OpenTraceWFn = unsafe extern "system" fn(*mut EventTraceLogfileW) -> u64;
type ProcessTraceFn = unsafe extern "system" fn(*const u64, u32, *const c_void, *const c_void) -> u32;
type CloseTraceFn = unsafe extern "system" fn(u64) -> u32;

/// Classifies `Microsoft-Windows-Kernel-Network` event IDs into `(is_send, is_recv)`.
pub(super) fn classify_kernel_net_event(event_id: u16) -> Option<bool> {
    match event_id {
        // TCP/UDP IPv4 & IPv6 Send
        10 | 26 | 42 | 58 => Some(true),
        // TCP/UDP IPv4 & IPv6 Recv
        11 | 27 | 43 | 59 => Some(false),
        _ => None,
    }
}

struct EtwNetTracker {
    module: HMODULE,
    control_trace: ControlTraceWFn,
    close_trace: CloseTraceFn,
    session_handle: u64,
    trace_handle: u64,
    totals: Arc<Mutex<HashMap<u32, (u64, u64)>>>,
    thread: Option<JoinHandle<()>>,
}

// SAFETY: Handles and function pointers are immutable once constructed and only torn down in Drop.
unsafe impl Send for EtwNetTracker {}

impl EtwNetTracker {
    fn try_start() -> Option<Self> {
        if !is_elevated() {
            return None;
        }
        // SAFETY: Loads `advapi32.dll` and starts a private real-time ETW session.
        let module = unsafe { LoadLibraryW(w!("advapi32.dll")) }.ok()?;
        let load = |name: &str| -> Option<*const c_void> {
            let c = CString::new(name).ok()?;
            unsafe { GetProcAddress(module, PCSTR(c.as_ptr().cast())).map(|f| f as *const c_void) }
        };
        let start_trace: StartTraceWFn = unsafe { std::mem::transmute(load("StartTraceW")?) };
        let control_trace: ControlTraceWFn = unsafe { std::mem::transmute(load("ControlTraceW")?) };
        let enable_trace: EnableTraceEx2Fn =
            unsafe { std::mem::transmute(load("EnableTraceEx2")?) };
        let open_trace: OpenTraceWFn = unsafe { std::mem::transmute(load("OpenTraceW")?) };
        let process_trace: ProcessTraceFn = unsafe { std::mem::transmute(load("ProcessTrace")?) };
        let close_trace: CloseTraceFn = unsafe { std::mem::transmute(load("CloseTrace")?) };

        let session_name = w!("MakoActivityNetTrace");
        let mut props_buf = build_trace_props_buf();
        // Clean up any leftover session from a previous crash before starting fresh.
        unsafe {
            let _ = control_trace(
                0,
                session_name,
                props_buf.as_mut_ptr().cast::<EventTraceProperties>(),
                EVENT_TRACE_CONTROL_STOP,
            );
        }

        let mut props_buf = build_trace_props_buf();
        let mut session_handle = 0u64;
        let status = unsafe {
            start_trace(
                &mut session_handle,
                session_name,
                props_buf.as_mut_ptr().cast::<EventTraceProperties>(),
            )
        };
        if status != NO_ERROR.0 || session_handle == 0 {
            unsafe {
                let _ = FreeLibrary(module);
            }
            return None;
        }

        let en_status = unsafe {
            enable_trace(
                session_handle,
                &KERNEL_NETWORK_PROVIDER,
                EVENT_CONTROL_CODE_ENABLE_PROVIDER,
                4, // TRACE_LEVEL_INFORMATION
                0x30, // KERNEL_NETWORK_KEYWORD_IPV4 | IPV6
                0,
                0,
                std::ptr::null(),
            )
        };
        if en_status != NO_ERROR.0 {
            let mut stop_buf = build_trace_props_buf();
            unsafe {
                let _ = control_trace(
                    session_handle,
                    session_name,
                    stop_buf.as_mut_ptr().cast::<EventTraceProperties>(),
                    EVENT_TRACE_CONTROL_STOP,
                );
                let _ = FreeLibrary(module);
            }
            return None;
        }

        let totals: Arc<Mutex<HashMap<u32, (u64, u64)>>> =
            Arc::new(Mutex::new(HashMap::with_capacity(128)));
        let ctx_ptr = Arc::into_raw(Arc::clone(&totals)) as *mut c_void;

        let mut logfile: EventTraceLogfileW = unsafe { std::mem::zeroed() };
        logfile.logger_name = session_name.as_ptr();
        logfile.process_trace_mode = PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
        logfile.event_record_callback = Some(etw_event_callback);
        logfile.context = ctx_ptr;

        let trace_handle = unsafe { open_trace(&mut logfile) };
        if trace_handle == INVALID_PROCESSTRACE_HANDLE {
            // Reclaim the leaked Arc passed into `logfile.context`.
            let _ = unsafe { Arc::from_raw(ctx_ptr.cast::<Mutex<HashMap<u32, (u64, u64)>>>()) };
            let mut stop_buf = build_trace_props_buf();
            unsafe {
                let _ = control_trace(
                    session_handle,
                    session_name,
                    stop_buf.as_mut_ptr().cast::<EventTraceProperties>(),
                    EVENT_TRACE_CONTROL_STOP,
                );
                let _ = FreeLibrary(module);
            }
            return None;
        }

        let ctx_addr = ctx_ptr as usize;
        let thread = thread::Builder::new()
            .name("mako-activity-etw".into())
            .spawn(move || {
                let handle = trace_handle;
                // SAFETY: Blocks on real-time ETW events until `ControlTraceW(STOP)` / `CloseTrace`.
                unsafe {
                    let _ = process_trace(&handle, 1, std::ptr::null(), std::ptr::null());
                    let _ = Arc::from_raw(
                        (ctx_addr as *const Mutex<HashMap<u32, (u64, u64)>>).cast_mut(),
                    );
                }
            })
            .ok();

        Some(Self {
            module,
            control_trace,
            close_trace,
            session_handle,
            trace_handle,
            totals,
            thread,
        })
    }

    fn snapshot_totals(&self) -> HashMap<u32, (u64, u64)> {
        self.totals
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

impl Drop for EtwNetTracker {
    fn drop(&mut self) {
        let mut stop_buf = build_trace_props_buf();
        // SAFETY: Stops our dedicated ETW session and closes the consumer handle so `ProcessTrace` exits.
        unsafe {
            let _ = (self.control_trace)(
                self.session_handle,
                w!("MakoActivityNetTrace"),
                stop_buf.as_mut_ptr().cast::<EventTraceProperties>(),
                EVENT_TRACE_CONTROL_STOP,
            );
            let _ = (self.close_trace)(self.trace_handle);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        unsafe {
            let _ = FreeLibrary(self.module);
        }
    }
}

fn build_trace_props_buf() -> Vec<u8> {
    let header_sz = std::mem::size_of::<EventTraceProperties>();
    let total_sz = header_sz + 512;
    let mut buf = vec![0u8; total_sz];
    // SAFETY: `buf` is zeroed and large enough for `EventTraceProperties` + session name space.
    unsafe {
        let props = &mut *(buf.as_mut_ptr().cast::<EventTraceProperties>());
        props.wnode.buffer_size = total_sz as u32;
        props.wnode.flags = WNODE_FLAG_TRACED_GUID;
        props.wnode.client_context = 1; // QPC clock
        props.buffer_size = 64; // 64 KB buffers
        props.minimum_buffers = 2;
        props.maximum_buffers = 8;
        props.log_file_mode = EVENT_TRACE_REAL_TIME_MODE;
        props.flush_timer = 1;
        props.logger_name_offset = header_sz as u32;
    }
    buf
}

unsafe extern "system" fn etw_event_callback(record: *mut EventRecord) {
    if record.is_null() {
        return;
    }
    // SAFETY: Windows passes a valid `EventRecord` pointer for the duration of this callback.
    let rec = unsafe { &*record };
    let Some(is_send) = classify_kernel_net_event(rec.event_header.event_descriptor.id) else {
        return;
    };
    if rec.user_data.is_null() || rec.user_data_length < 8 || rec.user_context.is_null() {
        return;
    }
    // SAFETY: `user_data_length >= 8`; first two LE u32 fields in Kernel-Network payload are (PID, size).
    let raw = unsafe { std::slice::from_raw_parts(rec.user_data, 8) };
    let pid = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
    let bytes = u64::from(u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]));
    if bytes == 0 {
        return;
    }
    // SAFETY: `user_context` holds a live `Arc<Mutex<HashMap<u32, (u64, u64)>>>` until `ProcessTrace` returns.
    let map = unsafe { &*(rec.user_context.cast::<Mutex<HashMap<u32, (u64, u64)>>>()) };
    if let Ok(mut guard) = map.lock() {
        let entry = guard.entry(pid).or_insert((0, 0));
        if is_send {
            entry.0 = entry.0.saturating_add(bytes);
        } else {
            entry.1 = entry.1.saturating_add(bytes);
        }
    }
}

/// Stateful Network telemetry sampler combining global `GetIfTable2`, per-process sockets,
/// and optional elevated ETW byte counters.
pub(super) struct NetworkSampler {
    baseline: Option<(u64, u64, u64, u64)>,
    prev_global: Option<(u64, u64, u64, u64)>,
    prev_proc_bytes: HashMap<u32, (u64, u64)>,
    etw: Option<EtwNetTracker>,
}

impl NetworkSampler {
    pub(super) fn new() -> Self {
        Self {
            baseline: None,
            prev_global: None,
            prev_proc_bytes: HashMap::new(),
            etw: EtwNetTracker::try_start(),
        }
    }

    pub(super) fn sample(&mut self, dt_secs: f64) -> (NetworkTotals, HashMap<u32, ProcessNetStats>) {
        let mut totals = NetworkTotals {
            etw_active: self.etw.is_some(),
            ..NetworkTotals::default()
        };

        if let Some(cur) = query_global_if_totals() {
            let base = *self.baseline.get_or_insert(cur);
            totals.packets_in = cur.0.saturating_sub(base.0);
            totals.packets_out = cur.1.saturating_sub(base.1);
            totals.data_rcvd = cur.2.saturating_sub(base.2);
            totals.data_sent = cur.3.saturating_sub(base.3);
            if let Some(prev) = self.prev_global
                && dt_secs > 0.05
            {
                totals.packets_in_per_sec =
                    (cur.0.saturating_sub(prev.0) as f64 / dt_secs).round() as u64;
                totals.packets_out_per_sec =
                    (cur.1.saturating_sub(prev.1) as f64 / dt_secs).round() as u64;
                totals.rcvd_per_sec =
                    (cur.2.saturating_sub(prev.2) as f64 / dt_secs).round() as u64;
                totals.sent_per_sec =
                    (cur.3.saturating_sub(prev.3) as f64 / dt_secs).round() as u64;
            }
            self.prev_global = Some(cur);
        }

        let conns = collect_connections_per_pid();
        let etw_totals = self.etw.as_ref().map(EtwNetTracker::snapshot_totals);

        let mut per_pid: HashMap<u32, ProcessNetStats> = HashMap::with_capacity(conns.len() + 16);
        for (pid, count) in conns {
            per_pid.entry(pid).or_default().connections = count;
        }
        if let Some(etw_map) = etw_totals {
            for (pid, (sent, rcvd)) in etw_map {
                let (prev_s, prev_r) = self.prev_proc_bytes.get(&pid).copied().unwrap_or((sent, rcvd));
                let entry = per_pid.entry(pid).or_default();
                entry.sent_bytes = sent;
                entry.rcvd_bytes = rcvd;
                if dt_secs > 0.05 {
                    entry.sent_per_sec = (sent.saturating_sub(prev_s) as f64 / dt_secs).round() as u64;
                    entry.rcvd_per_sec = (rcvd.saturating_sub(prev_r) as f64 / dt_secs).round() as u64;
                }
                self.prev_proc_bytes.insert(pid, (sent, rcvd));
            }
        }

        (totals, per_pid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows reads these by offset: one field of the wrong size and no event ever arrives.
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn trace_structures_lie_as_windows_reads_them() {
        use std::mem::{offset_of, size_of};
        assert_eq!(size_of::<EventTraceLogfileW>(), 448);
        assert_eq!(offset_of!(EventTraceLogfileW, buffer_callback), 400);
        assert_eq!(offset_of!(EventTraceLogfileW, event_record_callback), 424);
        assert_eq!(offset_of!(EventTraceLogfileW, context), 440);
        assert_eq!(size_of::<EventTraceProperties>(), 120);
        assert_eq!(size_of::<EventHeader>(), 80);
        assert_eq!(size_of::<EventRecord>(), 112);
    }

    #[test]
    fn classifies_kernel_network_event_ids() {
        assert_eq!(classify_kernel_net_event(10), Some(true));
        assert_eq!(classify_kernel_net_event(26), Some(true));
        assert_eq!(classify_kernel_net_event(42), Some(true));
        assert_eq!(classify_kernel_net_event(11), Some(false));
        assert_eq!(classify_kernel_net_event(27), Some(false));
        assert_eq!(classify_kernel_net_event(43), Some(false));
        assert_eq!(classify_kernel_net_event(99), None);
    }

    #[test]
    fn collects_real_network_interfaces_and_connections_without_admin() {
        let mut net = NetworkSampler::new();
        let (_totals, per_pid) = net.sample(1.0);
        // On any live Windows host at least System/svchost holds listening TCP/UDP endpoints.
        assert!(!per_pid.is_empty(), "expected at least one listening socket");
    }
}
