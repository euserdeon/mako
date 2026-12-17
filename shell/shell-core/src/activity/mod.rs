//! Platform-agnostic domain logic for Mako Activity Monitor.
//!
//! Pure data models, hierarchical process tree construction, sorting/filtering, telemetry history
//! ring buffer, formatting helpers, and persisted preferences (`activity.json`).

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::i18n::ActivityStrings;
use crate::menu_bar::fold_latin_lower;

/// Maximum samples retained in the live bottom telemetry graph (at 2s default = 3 minutes).
pub const HISTORY_CAPACITY: usize = 90;

/// Top-level Activity Monitor tabs in toolbar order (matching macOS Activity Monitor).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityTab {
    #[default]
    Cpu,
    Memory,
    Energy,
    Disk,
    Network,
}

impl ActivityTab {
    pub const ALL: [Self; 5] = [
        Self::Cpu,
        Self::Memory,
        Self::Energy,
        Self::Disk,
        Self::Network,
    ];

    /// Whether this tab is implemented in the current release; others stay visible and dimmed.
    pub const fn is_ready(self) -> bool {
        matches!(self, Self::Cpu | Self::Memory)
    }

    pub const fn label(self, s: &ActivityStrings) -> &'static str {
        match self {
            Self::Cpu => s.tab_cpu,
            Self::Memory => s.tab_memory,
            Self::Energy => s.tab_energy,
            Self::Disk => s.tab_disk,
            Self::Network => s.tab_network,
        }
    }

    pub const fn default_sort(self) -> SortState {
        match self {
            Self::Cpu | Self::Energy => SortState {
                column: ColumnId::CpuPercent,
                direction: SortDirection::Descending,
            },
            Self::Memory => SortState {
                column: ColumnId::Memory,
                direction: SortDirection::Descending,
            },
            Self::Disk | Self::Network => SortState {
                column: ColumnId::ProcessName,
                direction: SortDirection::Ascending,
            },
        }
    }

    pub const fn available_columns(self) -> &'static [ColumnId] {
        match self {
            Self::Cpu | Self::Energy => &[
                ColumnId::ProcessName,
                ColumnId::CpuPercent,
                ColumnId::CpuTime,
                ColumnId::Threads,
                ColumnId::WakeUps,
                ColumnId::Kind,
                ColumnId::Pid,
                ColumnId::User,
                ColumnId::Handles,
            ],
            Self::Memory => &[
                ColumnId::ProcessName,
                ColumnId::Memory,
                ColumnId::Commit,
                ColumnId::Shared,
                ColumnId::Threads,
                ColumnId::Kind,
                ColumnId::Pid,
                ColumnId::User,
            ],
            Self::Disk | Self::Network => &[
                ColumnId::ProcessName,
                ColumnId::Pid,
                ColumnId::User,
                ColumnId::Kind,
            ],
        }
    }

    /// Steps left or right among ready tabs (for keyboard arrow navigation).
    pub const fn step_ready(self, delta: i32) -> Self {
        match (self, delta > 0, delta < 0) {
            (Self::Cpu, true, _) => Self::Memory,
            (Self::Memory, _, true) => Self::Cpu,
            (Self::Memory, _, _) => Self::Memory,
            _ => Self::Cpu,
        }
    }
}

/// Which processes appear in the table, and whether they are arranged as a parent/child tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessFilter {
    #[default]
    All,
    Hierarchical,
    MyProcesses,
    Windowed,
}

impl ProcessFilter {
    pub const ALL: [Self; 4] = [
        Self::All,
        Self::Hierarchical,
        Self::MyProcesses,
        Self::Windowed,
    ];

    pub const fn label(self, s: &ActivityStrings) -> &'static str {
        match self {
            Self::All => s.filter_all,
            Self::Hierarchical => s.filter_hierarchical,
            Self::MyProcesses => s.filter_my_processes,
            Self::Windowed => s.filter_windowed,
        }
    }
}

/// Update frequency for background telemetry sampling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefreshInterval {
    Fast,
    #[default]
    Normal,
    Slow,
}

impl RefreshInterval {
    pub const ALL: [Self; 3] = [Self::Fast, Self::Normal, Self::Slow];

    pub const fn millis(self) -> u64 {
        match self {
            Self::Fast => 1_000,
            Self::Normal => 2_000,
            Self::Slow => 5_000,
        }
    }

    pub const fn label(self, s: &ActivityStrings) -> &'static str {
        match self {
            Self::Fast => s.refresh_fast,
            Self::Normal => s.refresh_normal,
            Self::Slow => s.refresh_slow,
        }
    }
}

/// Architecture / execution kind shown in the `Kind` column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ProcessKind {
    X64,
    X86,
    Arm64,
    System,
    #[default]
    Unknown,
}

impl ProcessKind {
    pub const fn label(self, s: &ActivityStrings) -> &'static str {
        match self {
            Self::X64 => s.kind_x64,
            Self::X86 => s.kind_x86,
            Self::Arm64 => s.kind_arm64,
            Self::System => s.kind_system,
            Self::Unknown => s.kind_unknown,
        }
    }

    const fn sort_rank(self) -> u8 {
        match self {
            Self::Arm64 => 0,
            Self::X64 => 1,
            Self::X86 => 2,
            Self::System => 3,
            Self::Unknown => 4,
        }
    }
}

/// Process table columns across CPU and Memory views.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColumnId {
    ProcessName,
    CpuPercent,
    CpuTime,
    Threads,
    WakeUps,
    Kind,
    Pid,
    User,
    Handles,
    Memory,
    Commit,
    Shared,
}

impl ColumnId {
    pub const fn label(self, s: &ActivityStrings) -> &'static str {
        match self {
            Self::ProcessName => s.col_process_name,
            Self::CpuPercent => s.col_cpu_percent,
            Self::CpuTime => s.col_cpu_time,
            Self::Threads => s.col_threads,
            Self::WakeUps => s.col_wake_ups,
            Self::Kind => s.col_kind,
            Self::Pid => s.col_pid,
            Self::User => s.col_user,
            Self::Handles => s.col_handles,
            Self::Memory => s.col_memory,
            Self::Commit => s.col_commit,
            Self::Shared => s.col_shared,
        }
    }

    pub const fn is_numeric(self) -> bool {
        !matches!(self, Self::ProcessName | Self::Kind | Self::User)
    }

    pub const fn can_hide(self) -> bool {
        !matches!(self, Self::ProcessName)
    }

    /// Default width in DIPs.
    pub const fn default_width(self) -> f32 {
        match self {
            Self::ProcessName => 230.0,
            Self::CpuPercent => 76.0,
            Self::CpuTime => 96.0,
            Self::Threads => 72.0,
            Self::WakeUps => 104.0,
            Self::Kind => 68.0,
            Self::Pid => 66.0,
            Self::User => 104.0,
            Self::Handles => 76.0,
            Self::Memory => 96.0,
            Self::Commit => 96.0,
            Self::Shared => 92.0,
        }
    }

    pub const fn min_width(self) -> f32 {
        match self {
            Self::ProcessName => 140.0,
            Self::CpuTime | Self::WakeUps | Self::User => 68.0,
            _ => 54.0,
        }
    }

    pub const fn max_width(self) -> f32 {
        match self {
            Self::ProcessName => 520.0,
            Self::User => 260.0,
            _ => 220.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortDirection {
    Ascending,
    #[default]
    Descending,
}

impl SortDirection {
    pub const fn toggle(self) -> Self {
        match self {
            Self::Ascending => Self::Descending,
            Self::Descending => Self::Ascending,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SortState {
    pub column: ColumnId,
    pub direction: SortDirection,
}

impl Default for SortState {
    fn default() -> Self {
        ActivityTab::Cpu.default_sort()
    }
}

impl SortState {
    /// Applies a header click: clicking the active column reverses it; a new column defaults to
    /// descending for numeric metrics and ascending for names/labels.
    pub const fn clicked(self, column: ColumnId) -> Self {
        if self.column as u8 == column as u8 {
            Self {
                column,
                direction: self.direction.toggle(),
            }
        } else {
            Self {
                column,
                direction: if column.is_numeric() {
                    SortDirection::Descending
                } else {
                    SortDirection::Ascending
                },
            }
        }
    }
}

/// Unique process identity resilient to Windows PID recycling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProcessKey {
    pub pid: u32,
    pub create_time: u64,
}

/// One sampled OS process entry.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessEntry {
    pub pid: u32,
    pub parent_pid: u32,
    pub create_time: u64,
    pub name: String,
    pub exe_path: Option<String>,
    pub user: String,
    pub kind: ProcessKind,
    pub has_window: bool,
    pub is_current_user: bool,
    pub cpu_percent: f32,
    pub cpu_time_secs: f64,
    pub threads: u32,
    pub handles: u32,
    pub wake_ups_per_sec: u64,
    pub memory_private_bytes: u64,
    pub memory_commit_bytes: u64,
    pub memory_shared_bytes: u64,
    pub memory_peak_bytes: u64,
    pub read_bytes: u64,
    pub write_bytes: u64,
    pub base_priority: i32,
    pub session_id: u32,
}

impl ProcessEntry {
    pub const fn key(&self) -> ProcessKey {
        ProcessKey {
            pid: self.pid,
            create_time: self.create_time,
        }
    }

    /// Whether this entry is a critical OS pseudo-process (System Idle Process / System) that
    /// should not be terminated.
    pub const fn is_kernel_pseudo(&self) -> bool {
        self.pid == 0 || self.pid == 4
    }
}

/// One visible row after filtering, searching, sorting, and optional tree expansion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayRow {
    pub index: usize,
    pub depth: u16,
    pub has_children: bool,
    pub expanded: bool,
}

/// Global CPU and memory telemetry shown in the bottom summary panel.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SystemSummary {
    pub cpu_system_pct: f32,
    pub cpu_user_pct: f32,
    pub cpu_idle_pct: f32,
    pub total_threads: u32,
    pub total_processes: u32,
    pub total_handles: u32,
    pub logical_cpus: u32,
    pub physical_memory_bytes: u64,
    pub memory_used_bytes: u64,
    pub memory_cached_bytes: u64,
    pub swap_used_bytes: u64,
    pub app_memory_bytes: u64,
    pub wired_memory_bytes: u64,
    pub commit_total_bytes: u64,
    pub commit_limit_bytes: u64,
    pub memory_pressure_pct: f32,
}

/// Single point in the rolling bottom telemetry history.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct HistorySample {
    pub cpu_system_pct: f32,
    pub cpu_user_pct: f32,
    pub memory_pressure_pct: f32,
}

/// Fixed-capacity oldest-to-newest history buffer for bottom graphs.
#[derive(Debug, Clone, PartialEq)]
pub struct TelemetryHistory {
    capacity: usize,
    samples: Vec<HistorySample>,
}

impl Default for TelemetryHistory {
    fn default() -> Self {
        Self::new(HISTORY_CAPACITY)
    }
}

impl TelemetryHistory {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(2);
        Self {
            capacity: cap,
            samples: Vec::with_capacity(cap),
        }
    }

    pub fn push(&mut self, sample: HistorySample) {
        if self.samples.len() >= self.capacity {
            self.samples.remove(0);
        }
        self.samples.push(sample);
    }

    pub fn samples(&self) -> &[HistorySample] {
        &self.samples
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }
}

/// Complete snapshot produced by the background sampler on each tick.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ActivitySnapshot {
    pub processes: Vec<ProcessEntry>,
    pub summary: SystemSummary,
}

/// Persisted user preferences (`%APPDATA%\MakoShell\activity.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ActivityPreferences {
    pub tab: ActivityTab,
    pub filter: ProcessFilter,
    pub refresh: RefreshInterval,
    pub cpu_sort: SortState,
    pub memory_sort: SortState,
    pub hidden_columns: Vec<ColumnId>,
    pub column_widths: HashMap<ColumnId, f32>,
    pub window_rect: Option<(i32, i32, i32, i32)>,
}

impl Default for ActivityPreferences {
    fn default() -> Self {
        Self {
            tab: ActivityTab::Cpu,
            filter: ProcessFilter::All,
            refresh: RefreshInterval::Normal,
            cpu_sort: ActivityTab::Cpu.default_sort(),
            memory_sort: ActivityTab::Memory.default_sort(),
            hidden_columns: Vec::new(),
            column_widths: HashMap::new(),
            window_rect: None,
        }
    }
}

impl ActivityPreferences {
    /// Clamps and validates all persisted values so older or edited files never break layout.
    pub fn sanitize(&mut self) {
        if !self.tab.is_ready() {
            self.tab = ActivityTab::Cpu;
        }
        self.hidden_columns.retain(|col| col.can_hide());
        self.hidden_columns.sort_by_key(|col| *col as u8);
        self.hidden_columns.dedup();
        self.column_widths.retain(|col, width| {
            if !width.is_finite() {
                return false;
            }
            *width = width.clamp(col.min_width(), col.max_width());
            true
        });
        if !ActivityTab::Cpu
            .available_columns()
            .contains(&self.cpu_sort.column)
        {
            self.cpu_sort = ActivityTab::Cpu.default_sort();
        }
        if !ActivityTab::Memory
            .available_columns()
            .contains(&self.memory_sort.column)
        {
            self.memory_sort = ActivityTab::Memory.default_sort();
        }
    }

    pub fn sort_for(&self, tab: ActivityTab) -> SortState {
        match tab {
            ActivityTab::Memory => self.memory_sort,
            _ => self.cpu_sort,
        }
    }

    pub fn sort_mut(&mut self, tab: ActivityTab) -> &mut SortState {
        match tab {
            ActivityTab::Memory => &mut self.memory_sort,
            _ => &mut self.cpu_sort,
        }
    }

    pub fn is_column_visible(&self, col: ColumnId) -> bool {
        !col.can_hide() || !self.hidden_columns.contains(&col)
    }

    /// Toggles visibility of `col` (`ProcessName` can never be hidden). Returns whether changed.
    pub fn toggle_column(&mut self, col: ColumnId) -> bool {
        if !col.can_hide() {
            return false;
        }
        if let Some(pos) = self.hidden_columns.iter().position(|&c| c == col) {
            self.hidden_columns.remove(pos);
        } else {
            self.hidden_columns.push(col);
        }
        true
    }

    /// Visible columns for `tab` in canonical order.
    pub fn visible_columns(&self, tab: ActivityTab) -> Vec<ColumnId> {
        tab.available_columns()
            .iter()
            .copied()
            .filter(|&col| self.is_column_visible(col))
            .collect()
    }

    pub fn column_width(&self, col: ColumnId) -> f32 {
        self.column_widths
            .get(&col)
            .copied()
            .unwrap_or_else(|| col.default_width())
            .clamp(col.min_width(), col.max_width())
    }

    pub fn set_column_width(&mut self, col: ColumnId, width: f32) {
        if width.is_finite() {
            self.column_widths
                .insert(col, width.clamp(col.min_width(), col.max_width()));
        }
    }

    pub fn from_json(raw: &str) -> Option<Self> {
        let mut prefs: Self = serde_json::from_str(raw).ok()?;
        prefs.sanitize();
        Some(prefs)
    }

    pub fn to_json_pretty(&self) -> Option<String> {
        serde_json::to_string_pretty(self).ok()
    }
}

/// Computes normalized total CPU percentage (`0.0..=100.0`) from 100ns FILETIME deltas.
pub fn compute_cpu_percent(delta_proc_100ns: u64, delta_wall_100ns: u64, logical_cpus: u32) -> f32 {
    if delta_wall_100ns == 0 {
        return 0.0;
    }
    let cpus = logical_cpus.max(1) as f64;
    let pct = (delta_proc_100ns as f64 / (delta_wall_100ns as f64 * cpus)) * 100.0;
    pct.clamp(0.0, 100.0) as f32
}

/// Computes `(system_pct, user_pct, idle_pct)` summing to 100.0 from `GetSystemTimes` deltas.
///
/// On Windows, `kernel_delta` already includes `idle_delta`.
pub fn compute_system_cpu_split(
    idle_delta: u64,
    kernel_delta: u64,
    user_delta: u64,
) -> (f32, f32, f32) {
    let total = kernel_delta.saturating_add(user_delta);
    if total == 0 {
        return (0.0, 0.0, 100.0);
    }
    let sys_only = kernel_delta.saturating_sub(idle_delta);
    let total_f = total as f64;
    let system = ((sys_only as f64 / total_f) * 100.0).clamp(0.0, 100.0) as f32;
    let user = ((user_delta as f64 / total_f) * 100.0).clamp(0.0, 100.0) as f32;
    let idle = (100.0 - system - user).clamp(0.0, 100.0);
    (system, user, idle)
}

/// Computes macOS-style memory pressure (`0..=100%`) combining physical utilization and commit ratio.
pub fn compute_memory_pressure(
    physical_total: u64,
    physical_used: u64,
    commit_total: u64,
    commit_limit: u64,
) -> f32 {
    let phys_ratio = if physical_total > 0 {
        (physical_used as f64 / physical_total as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let commit_ratio = if commit_limit > 0 {
        (commit_total as f64 / commit_limit as f64).clamp(0.0, 1.0)
    } else {
        phys_ratio
    };
    ((phys_ratio * 0.72 + commit_ratio * 0.28) * 100.0).clamp(0.0, 100.0) as f32
}

fn matches_query(proc: &ProcessEntry, folded_query: &str) -> bool {
    if folded_query.is_empty() {
        return true;
    }
    if fold_latin_lower(&proc.name).contains(folded_query) {
        return true;
    }
    if fold_latin_lower(&proc.user).contains(folded_query) {
        return true;
    }
    if proc.pid.to_string().contains(folded_query) {
        return true;
    }
    proc.exe_path
        .as_deref()
        .is_some_and(|p| fold_latin_lower(p).contains(folded_query))
}

fn passes_filter(proc: &ProcessEntry, filter: ProcessFilter) -> bool {
    match filter {
        ProcessFilter::All | ProcessFilter::Hierarchical => true,
        ProcessFilter::MyProcesses => proc.is_current_user,
        ProcessFilter::Windowed => proc.has_window,
    }
}

fn compare_processes(a: &ProcessEntry, b: &ProcessEntry, sort: SortState) -> Ordering {
    let primary = match sort.column {
        ColumnId::ProcessName => fold_latin_lower(&a.name).cmp(&fold_latin_lower(&b.name)),
        ColumnId::CpuPercent => a.cpu_percent.total_cmp(&b.cpu_percent),
        ColumnId::CpuTime => a.cpu_time_secs.total_cmp(&b.cpu_time_secs),
        ColumnId::Threads => a.threads.cmp(&b.threads),
        ColumnId::WakeUps => a.wake_ups_per_sec.cmp(&b.wake_ups_per_sec),
        ColumnId::Kind => a.kind.sort_rank().cmp(&b.kind.sort_rank()),
        ColumnId::Pid => a.pid.cmp(&b.pid),
        ColumnId::User => fold_latin_lower(&a.user).cmp(&fold_latin_lower(&b.user)),
        ColumnId::Handles => a.handles.cmp(&b.handles),
        ColumnId::Memory => a.memory_private_bytes.cmp(&b.memory_private_bytes),
        ColumnId::Commit => a.memory_commit_bytes.cmp(&b.memory_commit_bytes),
        ColumnId::Shared => a.memory_shared_bytes.cmp(&b.memory_shared_bytes),
    };
    let ordered = match sort.direction {
        SortDirection::Ascending => primary,
        SortDirection::Descending => primary.reverse(),
    };
    ordered
        .then_with(|| fold_latin_lower(&a.name).cmp(&fold_latin_lower(&b.name)))
        .then_with(|| a.pid.cmp(&b.pid))
}

/// Produces the ordered list of rows to display in the virtualized process table.
///
/// In [`ProcessFilter::Hierarchical`], processes form a parent-child forest sorted by `sort`
/// within each sibling group. When `query` is non-empty in hierarchical mode, matching descendants
/// keep their ancestors visible and expanded so the path to the match is never hidden.
pub fn build_visible_rows(
    processes: &[ProcessEntry],
    filter: ProcessFilter,
    query: &str,
    sort: SortState,
    collapsed_pids: &HashSet<u32>,
) -> Vec<DisplayRow> {
    let folded_query = fold_latin_lower(query.trim());

    if filter != ProcessFilter::Hierarchical {
        let mut indices: Vec<usize> = processes
            .iter()
            .enumerate()
            .filter(|(_, p)| passes_filter(p, filter) && matches_query(p, &folded_query))
            .map(|(idx, _)| idx)
            .collect();
        indices.sort_by(|&ia, &ib| compare_processes(&processes[ia], &processes[ib], sort));
        return indices
            .into_iter()
            .map(|index| DisplayRow {
                index,
                depth: 0,
                has_children: false,
                expanded: false,
            })
            .collect();
    }

    // Map each PID to its index in `processes`.
    let mut pid_to_idx: HashMap<u32, usize> = HashMap::with_capacity(processes.len());
    for (idx, p) in processes.iter().enumerate() {
        pid_to_idx.entry(p.pid).or_insert(idx);
    }

    // Build parent -> children lists, rejecting self-parents and PID-recycled parents (where the
    // alleged parent was created strictly after the child).
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); processes.len()];
    let mut has_valid_parent = vec![false; processes.len()];
    for (idx, p) in processes.iter().enumerate() {
        if p.parent_pid == 0 || p.parent_pid == p.pid {
            continue;
        }
        if let Some(&parent_idx) = pid_to_idx.get(&p.parent_pid) {
            let parent = &processes[parent_idx];
            let recycled =
                parent.create_time != 0 && p.create_time != 0 && parent.create_time > p.create_time;
            if !recycled {
                children[parent_idx].push(idx);
                has_valid_parent[idx] = true;
            }
        }
    }

    // Break any pathological cycles defensively before DFS.
    let mut roots: Vec<usize> = (0..processes.len())
        .filter(|&i| !has_valid_parent[i])
        .collect();
    for list in &mut children {
        list.sort_by(|&ia, &ib| compare_processes(&processes[ia], &processes[ib], sort));
    }
    roots.sort_by(|&ia, &ib| compare_processes(&processes[ia], &processes[ib], sort));

    // When searching, compute which nodes match directly or have a matching descendant.
    let searching = !folded_query.is_empty();
    let keep = if searching {
        let mut flags = vec![false; processes.len()];
        let mut visited = vec![false; processes.len()];
        fn mark_subtree(
            idx: usize,
            processes: &[ProcessEntry],
            children: &[Vec<usize>],
            query: &str,
            flags: &mut [bool],
            visited: &mut [bool],
        ) -> bool {
            if visited[idx] {
                return flags[idx];
            }
            visited[idx] = true;
            let mut matched = matches_query(&processes[idx], query);
            for &child in &children[idx] {
                if mark_subtree(child, processes, children, query, flags, visited) {
                    matched = true;
                }
            }
            flags[idx] = matched;
            matched
        }
        for &r in &roots {
            mark_subtree(r, processes, &children, &folded_query, &mut flags, &mut visited);
        }
        Some(flags)
    } else {
        None
    };

    let mut out = Vec::with_capacity(processes.len());
    let mut emitted = vec![false; processes.len()];

    #[allow(clippy::too_many_arguments)]
    fn visit(
        idx: usize,
        depth: u16,
        processes: &[ProcessEntry],
        children: &[Vec<usize>],
        keep: Option<&[bool]>,
        collapsed_pids: &HashSet<u32>,
        searching: bool,
        emitted: &mut [bool],
        out: &mut Vec<DisplayRow>,
    ) {
        if emitted[idx] {
            return;
        }
        if let Some(flags) = keep
            && !flags[idx]
        {
            return;
        }
        emitted[idx] = true;
        let visible_children: Vec<usize> = children[idx]
            .iter()
            .copied()
            .filter(|&c| keep.is_none_or(|flags| flags[c]))
            .collect();
        let has_children = !visible_children.is_empty();
        let expanded = has_children && (searching || !collapsed_pids.contains(&processes[idx].pid));
        out.push(DisplayRow {
            index: idx,
            depth,
            has_children,
            expanded,
        });
        if expanded {
            for child in visible_children {
                visit(
                    child,
                    depth.saturating_add(1),
                    processes,
                    children,
                    keep,
                    collapsed_pids,
                    searching,
                    emitted,
                    out,
                );
            }
        }
    }

    for &root in &roots {
        visit(
            root,
            0,
            processes,
            &children,
            keep.as_deref(),
            collapsed_pids,
            searching,
            &mut emitted,
            &mut out,
        );
    }
    out
}

/// Formats a process CPU percentage (`"42.7"`, `"0.0"`).
pub fn format_cpu_percent(pct: f32) -> String {
    let clamped = if pct.is_finite() {
        pct.clamp(0.0, 999.9)
    } else {
        0.0
    };
    format!("{clamped:.1}")
}

/// Formats a global CPU percentage with 2 decimals (`"16.15%"`).
pub fn format_percent_two(pct: f32) -> String {
    let clamped = if pct.is_finite() {
        pct.clamp(0.0, 100.0)
    } else {
        0.0
    };
    format!("{clamped:.2}%")
}

/// Formats accumulated CPU time like macOS Activity Monitor:
/// `H:MM:SS.cc` when >= 1 hour, `M:SS.cc` when >= 1 minute, `S.cc` when < 1 minute.
pub fn format_cpu_time(secs: f64) -> String {
    let total_cs = if secs.is_finite() && secs > 0.0 {
        (secs * 100.0).round() as u64
    } else {
        0
    };
    let cs = total_cs % 100;
    let total_secs = total_cs / 100;
    let s = total_secs % 60;
    let total_mins = total_secs / 60;
    let m = total_mins % 60;
    let h = total_mins / 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}.{cs:02}")
    } else if m > 0 {
        format!("{m}:{s:02}.{cs:02}")
    } else {
        format!("{s}.{cs:02}")
    }
}

/// Formats byte sizes in human-readable binary/decimal-friendly macOS style (`"1.42 GB"`, `"248.6 MB"`).
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    const TB: f64 = GB * 1024.0;
    let b = bytes as f64;
    if b >= TB {
        format!("{:.2} TB", b / TB)
    } else if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Formats integer counts with thousands separators (`"5,509"`).
pub fn format_count(n: u64) -> String {
    let raw = n.to_string();
    let len = raw.len();
    if len <= 3 {
        return raw;
    }
    let mut out = String::with_capacity(len + len / 3);
    for (i, ch) in raw.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Formats one process cell string for the requested column.
pub fn format_cell(proc: &ProcessEntry, col: ColumnId, strings: &ActivityStrings) -> String {
    match col {
        ColumnId::ProcessName => proc.name.clone(),
        ColumnId::CpuPercent => format_cpu_percent(proc.cpu_percent),
        ColumnId::CpuTime => format_cpu_time(proc.cpu_time_secs),
        ColumnId::Threads => format_count(u64::from(proc.threads)),
        ColumnId::WakeUps => format_count(proc.wake_ups_per_sec),
        ColumnId::Kind => proc.kind.label(strings).to_string(),
        ColumnId::Pid => proc.pid.to_string(),
        ColumnId::User => proc.user.clone(),
        ColumnId::Handles => format_count(u64::from(proc.handles)),
        ColumnId::Memory => format_bytes(proc.memory_private_bytes),
        ColumnId::Commit => format_bytes(proc.memory_commit_bytes),
        ColumnId::Shared => format_bytes(proc.memory_shared_bytes),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_proc(pid: u32, parent_pid: u32, name: &str, cpu: f32, mem: u64) -> ProcessEntry {
        ProcessEntry {
            pid,
            parent_pid,
            create_time: u64::from(pid) * 10,
            name: name.to_string(),
            exe_path: Some(format!(r"C:\Apps\{name}")),
            user: if pid < 10 {
                "SYSTEM".into()
            } else {
                "Daniel".into()
            },
            kind: ProcessKind::X64,
            has_window: pid >= 100,
            is_current_user: pid >= 10,
            cpu_percent: cpu,
            cpu_time_secs: f64::from(pid) * 12.5,
            threads: 8,
            handles: 120,
            wake_ups_per_sec: 42,
            memory_private_bytes: mem,
            memory_commit_bytes: mem + 1024,
            memory_shared_bytes: 512 * 1024,
            memory_peak_bytes: mem + 4096,
            read_bytes: 0,
            write_bytes: 0,
            base_priority: 8,
            session_id: 1,
        }
    }

    #[test]
    fn cpu_and_memory_math_clamp_and_sum_cleanly() {
        // 1 full core out of 4 = 25%
        let pct = compute_cpu_percent(10_000_000, 10_000_000, 4);
        assert!((pct - 25.0).abs() < 0.01);
        assert_eq!(compute_cpu_percent(100, 0, 8), 0.0);

        // Windows kernel includes idle: kernel=70, idle=50 => sys=20, user=30, idle=50.
        let (sys, usr, idle) = compute_system_cpu_split(50, 70, 30);
        assert!((sys - 20.0).abs() < 0.01);
        assert!((usr - 30.0).abs() < 0.01);
        assert!((idle - 50.0).abs() < 0.01);

        let pressure = compute_memory_pressure(16_000, 8_000, 12_000, 24_000);
        assert!((pressure - 50.0).abs() < 0.01);
    }

    #[test]
    fn formatting_matches_macos_activity_monitor_conventions() {
        assert_eq!(format_cpu_percent(42.74), "42.7");
        assert_eq!(format_percent_two(16.154), "16.15%");
        assert_eq!(format_cpu_time(2.26), "2.26");
        assert_eq!(format_cpu_time(335.43), "5:35.43");
        assert_eq!(format_cpu_time(14.0 * 3600.0 + 27.0 * 60.0 + 20.04), "14:27:20.04");
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512 * 1024), "512 KB");
        assert_eq!(format_bytes(256 * 1024 * 1024), "256.0 MB");
        assert_eq!(format_bytes(3 * 1024 * 1024 * 1024), "3.00 GB");
        assert_eq!(format_count(91), "91");
        assert_eq!(format_count(5_509), "5,509");
        assert_eq!(format_count(1_234_567), "1,234,567");
    }

    #[test]
    fn history_ring_buffer_caps_and_preserves_order() {
        let mut history = TelemetryHistory::new(3);
        for i in 1..=5 {
            history.push(HistorySample {
                cpu_system_pct: i as f32,
                cpu_user_pct: (i * 2) as f32,
                memory_pressure_pct: 50.0,
            });
        }
        assert_eq!(history.samples().len(), 3);
        assert_eq!(history.samples()[0].cpu_system_pct, 3.0);
        assert_eq!(history.samples()[2].cpu_system_pct, 5.0);
    }

    #[test]
    fn sorting_filtering_and_hierarchical_tree_work_with_collapse_and_search() {
        let procs = vec![
            sample_proc(4, 0, "System", 5.0, 50_000),
            sample_proc(100, 4, "mako-shell.exe", 12.0, 200_000),
            sample_proc(200, 100, "mako-finder.exe", 3.0, 150_000),
            sample_proc(300, 100, "mako-activity.exe", 8.0, 100_000),
        ];
        let collapsed = HashSet::new();

        // Flat sort by CPU desc.
        let flat = build_visible_rows(
            &procs,
            ProcessFilter::All,
            "",
            ActivityTab::Cpu.default_sort(),
            &collapsed,
        );
        let pids: Vec<u32> = flat.iter().map(|r| procs[r.index].pid).collect();
        assert_eq!(pids, vec![100, 300, 4, 200]);

        // Windowed filter excludes pid 4.
        let windowed = build_visible_rows(
            &procs,
            ProcessFilter::Windowed,
            "",
            ActivityTab::Cpu.default_sort(),
            &collapsed,
        );
        assert_eq!(windowed.len(), 3);
        assert!(windowed.iter().all(|r| procs[r.index].has_window));

        // Hierarchical tree preserves depth and sorts siblings by CPU desc.
        let tree = build_visible_rows(
            &procs,
            ProcessFilter::Hierarchical,
            "",
            ActivityTab::Cpu.default_sort(),
            &collapsed,
        );
        let shaped: Vec<(u32, u16, bool)> = tree
            .iter()
            .map(|r| (procs[r.index].pid, r.depth, r.has_children))
            .collect();
        assert_eq!(
            shaped,
            vec![(4, 0, true), (100, 1, true), (300, 2, false), (200, 2, false)]
        );

        // Collapsing PID 100 hides its children.
        let mut collapsed = HashSet::new();
        collapsed.insert(100);
        let tree_collapsed = build_visible_rows(
            &procs,
            ProcessFilter::Hierarchical,
            "",
            ActivityTab::Cpu.default_sort(),
            &collapsed,
        );
        let pids_collapsed: Vec<u32> = tree_collapsed.iter().map(|r| procs[r.index].pid).collect();
        assert_eq!(pids_collapsed, vec![4, 100]);

        // Searching for "finder" in hierarchical mode auto-expands ancestors even when collapsed.
        let tree_search = build_visible_rows(
            &procs,
            ProcessFilter::Hierarchical,
            "finder",
            ActivityTab::Cpu.default_sort(),
            &collapsed,
        );
        let pids_search: Vec<u32> = tree_search.iter().map(|r| procs[r.index].pid).collect();
        assert_eq!(pids_search, vec![4, 100, 200]);
    }

    #[test]
    fn preferences_round_trip_and_sanitize_old_or_invalid_values() {
        // Old/empty JSON loads defaults via #[serde(default)].
        let mut from_empty: ActivityPreferences = serde_json::from_str("{}").unwrap();
        from_empty.sanitize();
        assert_eq!(from_empty.tab, ActivityTab::Cpu);
        assert_eq!(from_empty.refresh, RefreshInterval::Normal);

        // Invalid hidden ProcessName, unavailable tab, and out-of-range widths are sanitized.
        let mut prefs = ActivityPreferences {
            tab: ActivityTab::Network,
            filter: ProcessFilter::Hierarchical,
            refresh: RefreshInterval::Fast,
            hidden_columns: vec![ColumnId::ProcessName, ColumnId::Handles, ColumnId::Handles],
            ..ActivityPreferences::default()
        };
        prefs.column_widths.insert(ColumnId::ProcessName, 10.0);
        prefs.column_widths.insert(ColumnId::CpuPercent, 9999.0);
        prefs.sanitize();

        assert_eq!(prefs.tab, ActivityTab::Cpu);
        assert_eq!(prefs.hidden_columns, vec![ColumnId::Handles]);
        assert_eq!(
            prefs.column_width(ColumnId::ProcessName),
            ColumnId::ProcessName.min_width()
        );
        assert_eq!(
            prefs.column_width(ColumnId::CpuPercent),
            ColumnId::CpuPercent.max_width()
        );

        let json = serde_json::to_string(&prefs).unwrap();
        let back: ActivityPreferences = serde_json::from_str(&json).unwrap();
        assert_eq!(back, prefs);
    }
}
