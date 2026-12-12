//! Windows shell / taskbar built-in tray item classifier.
//!
//! Matches localized Windows shell tooltips, UI Automation identifiers, and host executable
//! names so Mako's System Tray popover hides built-in Windows shell controls (volume, network,
//! battery, action center, clock, overflow chevron) that Mako already renders natively.
//! None of these match patterns are ever displayed to the user.

use crate::menu_bar::sanitize_tray_tooltip;

/// Returns `true` for built-in Windows shell/taskbar buttons that Mako already replaces natively
/// (clock, battery, network, volume, notification center, overflow chevron, show desktop).
pub fn is_builtin_windows_tray_item(name: &str, automation_id: &str, class_name: &str) -> bool {
    let aid = automation_id.trim().to_ascii_lowercase();
    let cls = class_name.trim().to_ascii_lowercase();
    let lower = sanitize_tray_tooltip(name).to_ascii_lowercase();

    if aid.contains("showhiddenicons")
        || aid.contains("chevron")
        || aid.contains("clockbutton")
        || aid.contains("systemtrayicon")
        || aid.contains("notificationcenter")
        || aid.contains("showdesktop")
        || aid.contains("actioncenter")
        || aid.contains("controlcenter")
        || aid.contains("omnibutton")
        || aid.contains("quicksettings")
        || aid.contains("inputindicator")
        || aid == "taskbarframe"
    {
        return true;
    }

    if cls.contains("showhiddenicons")
        || cls.contains("clock")
        || cls.contains("omnibutton")
        || cls.contains("notificationcenter")
        || cls.contains("showdesktop")
        || cls.contains("quicksettings")
    {
        return true;
    }

    // Filter standard localized built-in tooltips (EN-US & PT-BR) when automation_id is generic.
    const BUILTIN_EXACT: &[&str] = &[
        "show hidden icons",
        "mostrar ícones ocultos",
        "mostrar icones ocultos",
        "notification chevron",
        "show desktop",
        "mostrar área de trabalho",
        "mostrar area de trabalho",
        "action center",
        "central de ações",
        "central de acoes",
        "notification center",
        "central de notificações",
        "central de notificacoes",
        "system clock",
        "relógio do sistema",
        "relogio do sistema",
    ];
    if BUILTIN_EXACT.iter().any(|&b| lower == b) {
        return true;
    }

    // Built-in Windows 11 / 10 system tray tooltips (Volume, Network, Battery, Notifications, Input)
    // that Mako already provides natively in the top menu bar and Control Center.
    const BUILTIN_SUBSTRINGS: &[&str] = &[
        "alto-falantes",
        "alto falantes",
        "fones de ouvido",
        "fone de ouvido",
        "sem áudio",
        "sem audio",
        "mudo",
        "dispositivo de áudio",
        "dispositivo de audio",
        "speakers",
        "headphones",
        "headset",
        "volume",
        "muted",
        "audio device",
        "acesso à internet",
        "acesso a internet",
        "sem acesso à internet",
        "sem acesso a internet",
        "internet access",
        "no internet access",
        "status da bateria",
        "battery status",
        "disponível (conectada)",
        "disponivel (conectada)",
        "available (plugged in)",
        "teclado virtual",
        "touch keyboard",
        "windows ink",
        "reunir agora",
        "meet now",
    ];
    if BUILTIN_SUBSTRINGS.iter().any(|&sub| lower.contains(sub)) {
        return true;
    }

    if lower.starts_with("network ")
        || lower.starts_with("rede ")
        || lower.starts_with("rede:")
        || lower.starts_with("network:")
        || lower.starts_with("wi-fi")
        || lower.starts_with("ethernet")
        || lower.starts_with("som:")
        || lower.starts_with("sound:")
        || lower.starts_with("bateria")
        || lower.starts_with("battery")
    {
        return true;
    }

    false
}

/// Returns `true` for tray icons owned by built-in Windows shell host executables that Mako
/// already replaces (Volume, Network, Battery, Notifications, Input), while keeping useful
/// hardware utilities like Safely Remove Hardware / USB Eject.
pub fn is_builtin_windows_tray_exe(exe_path: Option<&str>, tooltip: &str) -> bool {
    let tip_lc = sanitize_tray_tooltip(tooltip).to_ascii_lowercase();
    // Always preserve USB / external media safe-removal icons even if hosted by Explorer.
    if tip_lc.contains("remover hardware")
        || tip_lc.contains("ejetar")
        || tip_lc.contains("safely remove")
        || tip_lc.contains("eject")
    {
        return false;
    }
    if is_builtin_windows_tray_item(&tip_lc, "", "") {
        return true;
    }
    let Some(exe) = exe_path else {
        return false;
    };
    let stem = crate::window::normalize_app_id(exe, "");
    matches!(
        stem.as_str(),
        "explorer"
            | "shellexperiencehost"
            | "shellhost"
            | "startmenuexperiencehost"
            | "searchhost"
            | "textinputhost"
            | "ctfmon"
            | "sndvol"
            | "sndvolsso"
            | "monotificationux"
            | "systemsettings"
    )
}
