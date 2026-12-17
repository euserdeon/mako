//! Energy Impact, Windows 11 Efficiency Mode (EcoQoS), and Battery telemetry helpers.

use std::collections::{HashMap, HashSet};
use std::ffi::{CString, c_void};

use shell_core::activity::{ProcessKey, compute_energy_impact, update_ema};
use shell_core::{BatteryStatus, PowerMode};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::core::{PCSTR, w};

use crate::system_status::query_battery_status_fast;

const PROCESS_POWER_THROTTLING_INFO_CLASS: u32 = 4;
const PROCESS_POWER_THROTTLING_CURRENT_VERSION: u32 = 1;
const PROCESS_POWER_THROTTLING_EXECUTION_SPEED: u32 = 0x1;

#[repr(C)]
struct ProcessPowerThrottlingState {
    version: u32,
    control_mask: u32,
    state_mask: u32,
}

type GetProcessInformationFn =
    unsafe extern "system" fn(HANDLE, u32, *mut c_void, u32) -> i32;

fn load_get_process_information() -> Option<GetProcessInformationFn> {
    // SAFETY: `kernel32.dll` is always loaded in every Win32 process.
    unsafe {
        let module = GetModuleHandleW(w!("kernel32.dll")).ok()?;
        let name = CString::new("GetProcessInformation").ok()?;
        let proc = GetProcAddress(module, PCSTR(name.as_ptr().cast()))?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            GetProcessInformationFn,
        >(proc))
    }
}

/// Checks whether a process handle currently has Windows 11 Efficiency Mode (EcoQoS) enabled.
pub(super) fn query_process_eco_qos(handle: HANDLE) -> bool {
    static FN: std::sync::OnceLock<Option<GetProcessInformationFn>> = std::sync::OnceLock::new();
    let Some(get_info) = *FN.get_or_init(load_get_process_information) else {
        return false;
    };
    let mut state = ProcessPowerThrottlingState {
        version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        control_mask: 0,
        state_mask: 0,
    };
    // SAFETY: `state` is properly initialized and sized for `ProcessPowerThrottling`.
    let ok = unsafe {
        get_info(
            handle,
            PROCESS_POWER_THROTTLING_INFO_CLASS,
            (&mut state as *mut ProcessPowerThrottlingState).cast(),
            std::mem::size_of::<ProcessPowerThrottlingState>() as u32,
        )
    };
    if ok == 0 {
        return false;
    }
    (state.control_mask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED) != 0
        && (state.state_mask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED) != 0
}

/// Tracks smoothed EMA `Avg Impact` per process and reads fast OS battery telemetry.
pub(super) struct EnergyTracker {
    avg_impact: HashMap<ProcessKey, f32>,
}

impl EnergyTracker {
    pub(super) fn new() -> Self {
        Self {
            avg_impact: HashMap::with_capacity(256),
        }
    }

    pub(super) fn evaluate(
        &mut self,
        key: ProcessKey,
        cpu_pct: f32,
        gpu_pct: f32,
        disk_bytes_per_sec: u64,
        wake_ups_per_sec: u64,
        eco_qos: bool,
    ) -> (f32, f32) {
        let impact =
            compute_energy_impact(cpu_pct, gpu_pct, disk_bytes_per_sec, wake_ups_per_sec, eco_qos);
        let prev = self.avg_impact.get(&key).copied().unwrap_or(0.0);
        let avg = update_ema(prev, impact, 0.22);
        self.avg_impact.insert(key, avg);
        (impact, avg)
    }

    pub(super) fn battery_status(&self) -> BatteryStatus {
        query_battery_status_fast(PowerMode::Balanced)
    }

    pub(super) fn retain_alive(&mut self, alive: &HashSet<ProcessKey>) {
        self.avg_impact.retain(|k, _| alive.contains(k));
    }
}
