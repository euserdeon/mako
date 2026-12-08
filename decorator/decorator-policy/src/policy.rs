//! 7-layer external pre-interaction safety gate and session fault quarantine ledger.
//!
//! Evaluated strictly from outside target processes using read-only OS queries BEFORE
//! any hook or handle escalation ever occurs.

use std::collections::HashMap;

use crate::config::{DecoratorConfig, FilterMode};

/// Own Mako executables — always use native `mako-chrome`, never third-party decoration.
const MAKO_OWN_EXECUTABLES: &[&str] = &[
    "mako-shell",
    "mako-finder",
    "mako-settings",
    "mako-calendar",
    "mako-decorator",
    "shell-recovery",
];

/// Window classes that must NEVER be touched (OS shell, UWP, custom-chrome browsers/Electron,
/// modern WinUI XAML apps, and 3D game engine viewports).
const BLOCKED_WINDOW_CLASSES: &[&str] = &[
    // Windows shell & desktop
    "progman",
    "workerw",
    "shell_traywnd",
    "shell_secondarytraywnd",
    "notifyiconoverflowwindow",
    "applicationframewindow",
    "windows.ui.core.corewindow",
    "foregroundstaging",
    "applicationmanager_desktopshellwindow",
    "multitaskingviewframe",
    "shell_inputswitchtoplevelwindow",
    "tasklistthumbnailwnd",
    "makoshelldockwindow",
    "makofinderwindow",
    "makodecoratorband",
    // Menus, tooltips, popups, dialogs
    "#32768",
    "#32769",
    "xaml_windowedpopupclass",
    "tooltips_class32",
    "sysshadow",
    "combolbox",
    "popuphost",
    // Custom-chrome frameworks (already render their own client titlebars/tabs)
    "chrome_widgetwin_0",
    "chrome_widgetwin_1",
    "chrome_widgetwin_2",
    "mozillawindowclass",
    "cascadia_hosting_window_class",
    "cabinetwclass",
    "explorewclass",
    // Game engines & media viewports
    "unrealwindow",
    "unitywndclass",
    "sdl_app",
    "glfw30",
    "valve001",
    "riotwindowclass",
    "cryengine",
    "r6game",
    "grcwindow",
];

/// Immutable safety denylist (exact lowercase stems) — cannot be overridden by user config.
const IMMUTABLE_SAFETY_EXE_EXACT: &[&str] = &[
    // Critical Windows processes
    "csrss",
    "dwm",
    "winlogon",
    "lsass",
    "services",
    "smss",
    "svchost",
    "explorer",
    "taskmgr",
    "consent",
    "lockapp",
    "shellexperiencehost",
    "startmenuexperiencehost",
    "searchhost",
    "searchapp",
    "textinputhost",
    "widgets",
    "screenclippinghost",
    "securityhealthsystray",
    "applicationframehost",
    "systemsettings",
    "systemsettingsbroker",
    "cmd",
    "conhost",
    "openconsole",
    "windowsterminal",
    "wt",
    // Anti-cheat services & agents
    "vgc",
    "vgtray",
    "beservice",
    "bedaisy",
    "easyanticheat",
    "easyanticheat_eos",
    "faceitclient",
    "faceitservice",
    "punkbuster",
    "pnkbstra",
    "pnkbstrb",
    "xhunter1",
    "mhyprot2",
    "gameguard",
    "npggnt",
    // Game launchers, capture & hardware overlays
    "steam",
    "steamwebhelper",
    "steamservice",
    "epicgameslauncher",
    "epicwebhelper",
    "battle.net",
    "agent",
    "eadesktop",
    "eabackgroundservice",
    "upc",
    "ubisoftconnect",
    "galaxyclient",
    "playnite.desktopapp",
    "playnite.fullscreenapp",
    "xboxpcapp",
    "rtss",
    "rtsshookloader64",
    "msiafterburner",
    "nvcontainer",
    "nvidia share",
    "obs64",
    "obs32",
    "discord",
    "overwolf",
];

/// Immutable safety prefixes (lowercase) covering versioned anti-cheats and game clients.
const IMMUTABLE_SAFETY_EXE_PREFIXES: &[&str] = &[
    "valorant",
    "riotclient",
    "easyanticheat",
    "battleye",
    "faceit",
    "nprotect",
    "gameguard",
    "genshinimpact",
    "starrail",
    "zenlesszonezero",
    "fortnite",
    "cs2",
    "dota2",
    "league of legends",
];

/// Common game install path fragments (lowercase, normalized with backslashes).
const GAME_DIR_FRAGMENTS: &[&str] = &[
    r"\steamlibrary\steamapps\common\",
    r"\steam\steamapps\common\",
    r"\epic games\",
    r"\riot games\",
    r"\xboxgames\",
    r"\ubisoft game launcher\games\",
    r"\ea games\",
    r"\origin games\",
    r"\gog galaxy\games\",
    r"\battle.net\",
];

/// Loaded DLL basenames (lowercase) strongly indicative of 3D games, anti-cheats, or overlays.
///
/// Intentionally does NOT block `d3d11.dll`/`dxgi.dll` alone since standard desktop apps use
/// Direct2D/DirectComposition for regular 2D UI.
const GAME_GRAPHICS_AND_ANTICHEAT_MODULES: &[&str] = &[
    "vulkan-1.dll",
    "d3d9.dll",
    "d3d12.dll",
    "opengl32.dll",
    "xinput1_3.dll",
    "xinput1_4.dll",
    "xinput9_1_0.dll",
    "dinput8.dll",
    "steam_api64.dll",
    "steam_api.dll",
    "gameoverlayrenderer64.dll",
    "gameoverlayrenderer.dll",
    "eossdk-win64-shipping.dll",
    "eosovh-win64-shipping.dll",
    "easyanticheat_x64.dll",
    "beclient_x64.dll",
    "rtsshooks64.dll",
    "graphics-hook64.dll",
    "nvapi64.dll",
    "nvngx_dlss.dll",
    "amd_ags_x64.dll",
    "unityplayer.dll",
    "sdl2.dll",
    "sdl3.dll",
    "glfw3.dll",
];

/// Read-only external snapshot of a top-level Win32 window collected BEFORE any attach.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WindowCandidate {
    pub hwnd: u64,
    pub pid: u32,
    pub tid: u32,
    pub class_name: String,
    pub exe_path: String,
    pub is_visible: bool,
    pub is_cloaked: bool,
    pub is_minimized: bool,
    pub width: i32,
    pub height: i32,
    pub has_caption: bool,
    pub is_child: bool,
    pub is_bare_popup: bool,
    pub is_tool_window: bool,
    pub is_no_activate: bool,
    pub is_layered: bool,
    pub is_fullscreen_on_monitor: bool,
    pub d3d_fullscreen_active: bool,
    pub process_query_denied: bool,
    pub is_protected_process: bool,
    pub is_elevated_above_host: bool,
    pub is_app_container: bool,
    pub is_wow64_mismatch: bool,
    pub has_standard_dwm_caption_bounds: bool,
    /// Optional lowercase loaded DLL basenames (populated only if Layers 1-5 passed).
    pub loaded_modules: Vec<String>,
}

/// Specific reason a candidate window was rejected by the 7-layer safety gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectReason {
    FeatureDisabled,
    InvalidOrHidden,
    OwnMakoProcess,
    IncompatibleWindowStyle,
    TooSmall,
    FullscreenWindow,
    FullscreenGameSessionActive,
    BlockedWindowClass,
    AccessDeniedOrProtected,
    HigherIntegrityLevel,
    UwpAppContainer,
    ArchitectureMismatch,
    ImmutableSafetyDenylist,
    GameDirectoryHeuristic,
    Quarantined,
    NotInAllowlist,
    UserDenylisted,
    GameGraphicsModuleDetected,
    CustomNonClientChrome,
}

/// Result of evaluating a `WindowCandidate`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EligibilityDecision {
    Approve,
    Reject(RejectReason),
}

/// Recorded runtime fault entry inside `QuarantineLedger`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuarantineEntry {
    pub exe_name: String,
    pub class_name: String,
    pub fault_count: u32,
    pub last_reason: String,
}

/// Session-scoped circuit-breaker preventing retries on apps/classes that errored or detached.
#[derive(Debug, Clone, Default)]
pub struct QuarantineLedger {
    entries: HashMap<(String, String), QuarantineEntry>,
}

impl QuarantineLedger {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a fault for `(exe_name, class_name)`. Returns `true` if now quarantined.
    pub fn record_fault(
        &mut self,
        exe_name: &str,
        class_name: &str,
        reason: impl Into<String>,
        threshold: u32,
    ) -> bool {
        let exe_key = normalize_exe_name(exe_name);
        let cls_key = class_name.trim().to_ascii_lowercase();
        let entry = self
            .entries
            .entry((exe_key.clone(), cls_key.clone()))
            .or_insert_with(|| QuarantineEntry {
                exe_name: exe_key,
                class_name: cls_key,
                fault_count: 0,
                last_reason: String::new(),
            });
        entry.fault_count = entry.fault_count.saturating_add(1);
        entry.last_reason = reason.into();
        entry.fault_count >= threshold.max(1)
    }

    pub fn is_quarantined(&self, exe_name: &str, class_name: &str, threshold: u32) -> bool {
        let exe_key = normalize_exe_name(exe_name);
        let cls_key = class_name.trim().to_ascii_lowercase();
        self.entries
            .get(&(exe_key, cls_key))
            .is_some_and(|e| e.fault_count >= threshold.max(1))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn entries(&self) -> impl Iterator<Item = &QuarantineEntry> {
        self.entries.values()
    }
}

/// Normalizes an executable path or filename into a lowercase stem without `.exe`.
pub fn normalize_exe_name(path_or_name: &str) -> String {
    let trimmed = path_or_name.trim().trim_matches('"');
    let base = trimmed
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(trimmed)
        .to_ascii_lowercase();
    base.strip_suffix(".exe").unwrap_or(&base).to_string()
}

/// Evaluates Layers 1–5 (and Layer 7 geometry) BEFORE doing an optional Layer 6 module snapshot.
///
/// Calling this first ensures we NEVER call `CreateToolhelp32Snapshot(TH32CS_SNAPMODULE)` on
/// protected processes, games, anti-cheats, custom-chrome apps, or non-allowlisted processes.
pub fn evaluate_pre_module_scan(
    c: &WindowCandidate,
    cfg: &DecoratorConfig,
    quarantine: &QuarantineLedger,
) -> EligibilityDecision {
    if !cfg.enabled {
        return EligibilityDecision::Reject(RejectReason::FeatureDisabled);
    }

    // Layer 1: Basic window visibility, style & size checks (zero process access)
    if c.hwnd == 0 || !c.is_visible || c.is_cloaked || c.is_minimized {
        return EligibilityDecision::Reject(RejectReason::InvalidOrHidden);
    }
    if !c.has_caption
        || c.is_child
        || c.is_bare_popup
        || c.is_tool_window
        || c.is_no_activate
        || c.is_layered
    {
        return EligibilityDecision::Reject(RejectReason::IncompatibleWindowStyle);
    }
    if c.width < 160 || c.height < 80 {
        return EligibilityDecision::Reject(RejectReason::TooSmall);
    }

    // Layer 2: Fullscreen & active D3D/Vulkan game session guard
    if c.d3d_fullscreen_active {
        return EligibilityDecision::Reject(RejectReason::FullscreenGameSessionActive);
    }
    if c.is_fullscreen_on_monitor {
        return EligibilityDecision::Reject(RejectReason::FullscreenWindow);
    }

    // Layer 3: Window class denylist
    let cls_lower = c.class_name.trim().to_ascii_lowercase();
    if cls_lower.is_empty()
        || BLOCKED_WINDOW_CLASSES.iter().any(|&b| cls_lower == b)
        || cls_lower.contains("popup")
        || cls_lower.contains("tooltip")
        || cls_lower.contains("menu")
        || cls_lower.starts_with("chrome_widgetwin")
        || cls_lower.starts_with("mako")
    {
        return EligibilityDecision::Reject(RejectReason::BlockedWindowClass);
    }

    // Layer 4: Process protection, integrity, AppContainer & architecture gates
    if c.process_query_denied || c.is_protected_process {
        return EligibilityDecision::Reject(RejectReason::AccessDeniedOrProtected);
    }
    if c.is_elevated_above_host {
        return EligibilityDecision::Reject(RejectReason::HigherIntegrityLevel);
    }
    if c.is_app_container {
        return EligibilityDecision::Reject(RejectReason::UwpAppContainer);
    }
    if c.is_wow64_mismatch {
        return EligibilityDecision::Reject(RejectReason::ArchitectureMismatch);
    }

    // Layer 5: Process name, immutable safety denylist, game directory heuristic, quarantine & user mode
    let exe_stem = normalize_exe_name(&c.exe_path);
    if exe_stem.is_empty() {
        return EligibilityDecision::Reject(RejectReason::AccessDeniedOrProtected);
    }
    if MAKO_OWN_EXECUTABLES.iter().any(|&m| exe_stem == m) {
        return EligibilityDecision::Reject(RejectReason::OwnMakoProcess);
    }
    if IMMUTABLE_SAFETY_EXE_EXACT.iter().any(|&s| exe_stem == s)
        || IMMUTABLE_SAFETY_EXE_PREFIXES
            .iter()
            .any(|&p| exe_stem.starts_with(p))
    {
        return EligibilityDecision::Reject(RejectReason::ImmutableSafetyDenylist);
    }

    if cfg.exclude_game_directories {
        let path_norm = c.exe_path.replace('/', "\\").to_ascii_lowercase();
        if GAME_DIR_FRAGMENTS.iter().any(|&frag| path_norm.contains(frag)) {
            return EligibilityDecision::Reject(RejectReason::GameDirectoryHeuristic);
        }
    }

    if quarantine.is_quarantined(&exe_stem, &cls_lower, cfg.max_faults_before_quarantine) {
        return EligibilityDecision::Reject(RejectReason::Quarantined);
    }

    if cfg
        .denylist
        .iter()
        .any(|d| normalize_exe_name(d) == exe_stem)
    {
        return EligibilityDecision::Reject(RejectReason::UserDenylisted);
    }

    if cfg.filter_mode == FilterMode::Allowlist
        && !cfg
            .allowlist
            .iter()
            .any(|a| normalize_exe_name(a) == exe_stem)
    {
        return EligibilityDecision::Reject(RejectReason::NotInAllowlist);
    }

    // Layer 7: Standard DWM caption geometry check (skips frameless/custom-chrome Win32 apps)
    if !c.has_standard_dwm_caption_bounds {
        return EligibilityDecision::Reject(RejectReason::CustomNonClientChrome);
    }

    EligibilityDecision::Approve
}

/// Runs the complete 7-layer external safety gate (including Layer 6 loaded-module heuristic).
pub fn evaluate_window(
    c: &WindowCandidate,
    cfg: &DecoratorConfig,
    quarantine: &QuarantineLedger,
) -> EligibilityDecision {
    let pre = evaluate_pre_module_scan(c, cfg, quarantine);
    if pre != EligibilityDecision::Approve {
        return pre;
    }

    // Layer 6: 3D game / anti-cheat / overlay DLL heuristic (cached per PID by host)
    if cfg.exclude_3d_graphics_modules {
        for module in &c.loaded_modules {
            let m = module.trim().to_ascii_lowercase();
            if GAME_GRAPHICS_AND_ANTICHEAT_MODULES.iter().any(|&g| m == g) {
                return EligibilityDecision::Reject(RejectReason::GameGraphicsModuleDetected);
            }
        }
    }

    EligibilityDecision::Approve
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eligible_notepad() -> WindowCandidate {
        WindowCandidate {
            hwnd: 0x1234,
            pid: 5555,
            tid: 6666,
            class_name: "Notepad".to_string(),
            exe_path: r"C:\Windows\System32\notepad.exe".to_string(),
            is_visible: true,
            is_cloaked: false,
            is_minimized: false,
            width: 900,
            height: 600,
            has_caption: true,
            is_child: false,
            is_bare_popup: false,
            is_tool_window: false,
            is_no_activate: false,
            is_layered: false,
            is_fullscreen_on_monitor: false,
            d3d_fullscreen_active: false,
            process_query_denied: false,
            is_protected_process: false,
            is_elevated_above_host: false,
            is_app_container: false,
            is_wow64_mismatch: false,
            has_standard_dwm_caption_bounds: true,
            loaded_modules: vec!["ntdll.dll".into(), "user32.dll".into(), "d3d11.dll".into()],
        }
    }

    #[test]
    fn default_config_is_disabled_and_allowlist() {
        let cfg = DecoratorConfig::default();
        assert!(!cfg.enabled);
        assert_eq!(cfg.filter_mode, FilterMode::Allowlist);
        let q = QuarantineLedger::new();
        assert_eq!(
            evaluate_window(&eligible_notepad(), &cfg, &q),
            EligibilityDecision::Reject(RejectReason::FeatureDisabled)
        );
    }

    #[test]
    fn seven_layer_policy_table() {
        let mut cfg = DecoratorConfig {
            enabled: true,
            filter_mode: FilterMode::Denylist,
            ..Default::default()
        };
        let q = QuarantineLedger::new();

        type Case = (&'static str, fn(&mut WindowCandidate), EligibilityDecision);
        let cases: &[Case] = &[
            ("eligible notepad passes (even with d3d11.dll)", |_| {}, EligibilityDecision::Approve),
            (
                "mako own process excluded",
                |c| c.exe_path = r"X:\Projects\mako\dist\mako-finder.exe".into(),
                EligibilityDecision::Reject(RejectReason::OwnMakoProcess),
            ),
            (
                "fullscreen window rejected",
                |c| c.is_fullscreen_on_monitor = true,
                EligibilityDecision::Reject(RejectReason::FullscreenWindow),
            ),
            (
                "active D3D game session pauses decorator",
                |c| c.d3d_fullscreen_active = true,
                EligibilityDecision::Reject(RejectReason::FullscreenGameSessionActive),
            ),
            (
                "chromium custom chrome class blocked",
                |c| c.class_name = "Chrome_WidgetWin_1".into(),
                EligibilityDecision::Reject(RejectReason::BlockedWindowClass),
            ),
            (
                "unreal engine game class blocked",
                |c| c.class_name = "UnrealWindow".into(),
                EligibilityDecision::Reject(RejectReason::BlockedWindowClass),
            ),
            (
                "protected PPL process blocked",
                |c| c.is_protected_process = true,
                EligibilityDecision::Reject(RejectReason::AccessDeniedOrProtected),
            ),
            (
                "elevated admin process blocked",
                |c| c.is_elevated_above_host = true,
                EligibilityDecision::Reject(RejectReason::HigherIntegrityLevel),
            ),
            (
                "UWP AppContainer blocked",
                |c| c.is_app_container = true,
                EligibilityDecision::Reject(RejectReason::UwpAppContainer),
            ),
            (
                "WOW64 32-bit mismatch skipped cleanly in v1",
                |c| c.is_wow64_mismatch = true,
                EligibilityDecision::Reject(RejectReason::ArchitectureMismatch),
            ),
            (
                "valorant anti-cheat blocked immutably",
                |c| c.exe_path = r"C:\Program Files\Riot Vanguard\vgc.exe".into(),
                EligibilityDecision::Reject(RejectReason::ImmutableSafetyDenylist),
            ),
            (
                "steam launcher blocked immutably",
                |c| c.exe_path = r"C:\Program Files (x86)\Steam\steam.exe".into(),
                EligibilityDecision::Reject(RejectReason::ImmutableSafetyDenylist),
            ),
            (
                "game installed inside SteamLibrary blocked",
                |c| c.exe_path = r"D:\SteamLibrary\steamapps\common\MyGame\game.exe".into(),
                EligibilityDecision::Reject(RejectReason::GameDirectoryHeuristic),
            ),
            (
                "vulkan game module detected in layer 6",
                |c| c.loaded_modules.push("vulkan-1.dll".into()),
                EligibilityDecision::Reject(RejectReason::GameGraphicsModuleDetected),
            ),
            (
                "custom frameless app without DWM caption bounds rejected",
                |c| c.has_standard_dwm_caption_bounds = false,
                EligibilityDecision::Reject(RejectReason::CustomNonClientChrome),
            ),
        ];

        for &(label, mutate, expected) in cases {
            let mut cand = eligible_notepad();
            mutate(&mut cand);
            assert_eq!(evaluate_window(&cand, &cfg, &q), expected, "case failed: {label}");
        }

        // Allowlist mode blocks unlisted apps even if safe
        cfg.filter_mode = FilterMode::Allowlist;
        let mut custom = eligible_notepad();
        custom.exe_path = r"C:\Tools\mycustomapp.exe".into();
        assert_eq!(
            evaluate_window(&custom, &cfg, &q),
            EligibilityDecision::Reject(RejectReason::NotInAllowlist)
        );
        // Immutable safety denylist STILL blocks even if user forces it into allowlist!
        cfg.allowlist.push("vgc".into());
        let mut vanguard = eligible_notepad();
        vanguard.exe_path = r"C:\Program Files\Riot Vanguard\vgc.exe".into();
        assert_eq!(
            evaluate_window(&vanguard, &cfg, &q),
            EligibilityDecision::Reject(RejectReason::ImmutableSafetyDenylist)
        );
    }

    #[test]
    fn quarantine_circuit_breaker_blocks_after_first_fault() {
        let cfg = DecoratorConfig {
            enabled: true,
            filter_mode: FilterMode::Allowlist,
            ..Default::default()
        };
        let mut q = QuarantineLedger::new();
        let cand = eligible_notepad();

        assert_eq!(evaluate_window(&cand, &cfg, &q), EligibilityDecision::Approve);
        assert!(q.record_fault("notepad.exe", "Notepad", "DIB creation failed", cfg.max_faults_before_quarantine));
        assert_eq!(
            evaluate_window(&cand, &cfg, &q),
            EligibilityDecision::Reject(RejectReason::Quarantined)
        );
        q.clear();
        assert_eq!(evaluate_window(&cand, &cfg, &q), EligibilityDecision::Approve);
    }
}
