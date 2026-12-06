use serde::{Deserialize, Serialize};

/// Active UI language for Mako Shell's top menu bar, panels, and dialogs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    PtBr,
    EnUs,
}

impl Language {
    /// Resolves a Windows/BCP-47 locale tag (e.g. `"pt-BR"`, `"pt"`, `"en-US"`) to a supported `Language`.
    pub fn from_locale_tag(tag: &str) -> Self {
        let lower = tag.trim().to_ascii_lowercase();
        if lower.starts_with("pt") {
            Self::PtBr
        } else {
            Self::EnUs
        }
    }

    pub const fn code(self) -> &'static str {
        match self {
            Self::PtBr => "pt-BR",
            Self::EnUs => "en-US",
        }
    }
}

/// User preference for UI language persisted in `dock.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LanguagePreference {
    #[default]
    Auto,
    PtBr,
    EnUs,
}

impl LanguagePreference {
    pub const fn resolve(self, system_lang: Language) -> Language {
        match self {
            Self::Auto => system_lang,
            Self::PtBr => Language::PtBr,
            Self::EnUs => Language::EnUs,
        }
    }
}

/// Complete localized copy for the Mako top menu bar, dropdown menus, panels, and dialogs.
#[derive(Debug, Clone, Copy)]
pub struct UiStrings {
    pub lang: Language,
    // Top-level horizontal menus
    pub menu_file: &'static str,
    pub menu_edit: &'static str,
    pub menu_view: &'static str,
    pub menu_go: &'static str,
    pub menu_window: &'static str,
    pub menu_help: &'static str,

    // Mako Shark menu
    pub about_mako: &'static str,
    pub mako_preferences: &'static str,
    pub appearance: &'static str,
    pub theme_light: &'static str,
    pub theme_dark: &'static str,
    pub theme_dynamic_light: &'static str,
    pub theme_dynamic_dark: &'static str,
    pub force_quit: &'static str,
    pub sleep: &'static str,
    pub restart: &'static str,
    pub shutdown: &'static str,
    pub lock_screen: &'static str,
    pub quit_mako_restore: &'static str,

    // App lifecycle menu
    pub about_prefix: &'static str,
    pub hide_prefix: &'static str,
    pub hide_others: &'static str,
    pub show_all: &'static str,
    pub quit_prefix: &'static str,

    // File menu
    pub new_finder_window: &'static str,
    pub new_window: &'static str,
    pub new_folder: &'static str,
    pub open: &'static str,
    pub save: &'static str,
    pub print: &'static str,
    pub get_info: &'static str,
    pub close_window: &'static str,

    // Edit menu
    pub undo: &'static str,
    pub redo: &'static str,
    pub cut: &'static str,
    pub copy: &'static str,
    pub paste: &'static str,
    pub select_all: &'static str,
    pub find: &'static str,

    // View menu
    pub as_icons: &'static str,
    pub as_list: &'static str,
    pub as_columns: &'static str,
    pub show_hidden_files: &'static str,
    pub refresh: &'static str,
    pub zoom_in: &'static str,
    pub zoom_out: &'static str,
    pub actual_size: &'static str,
    pub toggle_fullscreen: &'static str,

    // Go menu
    pub go_recents: &'static str,
    pub go_home: &'static str,
    pub go_desktop: &'static str,
    pub go_documents: &'static str,
    pub go_downloads: &'static str,
    pub go_pictures: &'static str,
    pub go_music: &'static str,
    pub go_this_pc: &'static str,
    pub go_terminal: &'static str,

    // Window menu
    pub minimize: &'static str,
    pub maximize_restore: &'static str,
    pub tile_left: &'static str,
    pub tile_right: &'static str,
    pub center_window: &'static str,
    pub bring_all_to_front: &'static str,

    // Help menu
    pub app_help: &'static str,
    pub mako_shortcuts: &'static str,
    pub mako_search: &'static str,

    // Battery panel
    pub battery_title: &'static str,
    pub power_source_battery: &'static str,
    pub power_source_ac: &'static str,
    pub charging: &'static str,
    pub fully_charged: &'static str,
    pub calculating_time: &'static str,
    pub remaining_suffix: &'static str,
    pub power_mode_label: &'static str,
    pub power_saver: &'static str,
    pub power_balanced: &'static str,
    pub power_performance: &'static str,

    // Network panel
    pub wifi_title: &'static str,
    pub ethernet_connected: &'static str,
    pub disconnected: &'static str,
    pub connected: &'static str,
    pub available_networks: &'static str,
    pub no_networks_found: &'static str,
    pub network_settings: &'static str,
    pub wifi_off: &'static str,

    // Spotlight Search
    pub search_placeholder: &'static str,
    pub search_calculator: &'static str,
    pub search_apps: &'static str,
    pub search_folders: &'static str,
    pub search_recent: &'static str,
    pub search_copy_hint: &'static str,
    pub search_no_results: &'static str,

    // Control Center
    pub control_center_title: &'static str,
    pub bluetooth: &'static str,
    pub focus_dnd: &'static str,
    pub dnd_on: &'static str,
    pub dnd_off: &'static str,
    pub on_label: &'static str,
    pub off_label: &'static str,
    pub display_brightness: &'static str,
    pub brightness_unavailable: &'static str,
    pub sound_volume: &'static str,
    pub muted_label: &'static str,
    pub output_device: &'static str,
    pub sound_settings: &'static str,
    pub now_playing: &'static str,
    pub nothing_playing: &'static str,

    // Calendar & Notifications panel
    pub today: &'static str,
    pub notifications_agenda: &'static str,
    pub open_notifications: &'static str,
    pub open_calendar_settings: &'static str,

    // Dialogs (About, Preferences, Force Quit, Power Confirm, Shortcuts)
    pub version_label: &'static str,
    pub system_label: &'static str,
    pub processor_label: &'static str,
    pub memory_label: &'static str,
    pub display_label: &'static str,
    pub close_btn: &'static str,
    pub cancel_btn: &'static str,
    pub confirm_btn: &'static str,
    pub force_quit_title: &'static str,
    pub force_quit_subtitle: &'static str,
    pub force_quit_btn: &'static str,
    pub no_open_apps: &'static str,
    pub confirm_sleep_title: &'static str,
    pub confirm_sleep_body: &'static str,
    pub confirm_restart_title: &'static str,
    pub confirm_restart_body: &'static str,
    pub confirm_shutdown_title: &'static str,
    pub confirm_shutdown_body: &'static str,
    pub prefs_title: &'static str,
    pub prefs_section_bar: &'static str,
    pub prefs_section_dock: &'static str,
    pub prefs_section_theme: &'static str,
    pub prefs_enable_bar: &'static str,
    pub prefs_multi_monitor: &'static str,
    pub prefs_fullscreen_hide: &'static str,
    pub prefs_battery_pct: &'static str,
    pub prefs_clock_format: &'static str,
    pub prefs_language: &'static str,
    pub prefs_replace_taskbar: &'static str,
    pub prefs_autostart: &'static str,
    pub prefs_auto: &'static str,
    pub shortcuts_title: &'static str,
    pub dock_menu_preferences: &'static str,
    pub dock_menu_top_bar: &'static str,
    pub dock_menu_replace_taskbar: &'static str,
    pub dock_menu_autostart: &'static str,
    pub dock_menu_pin: &'static str,
    pub dock_menu_unpin: &'static str,
    pub dock_menu_close: &'static str,
    pub dock_menu_quit: &'static str,

    // Calendar names
    pub weekdays_short: [&'static str; 7],
    pub weekdays_letter: [&'static str; 7],
    pub weekdays_full: [&'static str; 7],
    pub months_short: [&'static str; 12],
    pub months_full: [&'static str; 12],
}

pub const STRINGS_PT_BR: UiStrings = UiStrings {
    lang: Language::PtBr,
    menu_file: "Arquivo",
    menu_edit: "Editar",
    menu_view: "Visualizar",
    menu_go: "Ir",
    menu_window: "Janela",
    menu_help: "Ajuda",

    about_mako: "Sobre o Mako",
    mako_preferences: "Preferências do Mako…",
    appearance: "Aparência",
    theme_light: "Claro",
    theme_dark: "Escuro",
    theme_dynamic_light: "Dinâmico (Claro)",
    theme_dynamic_dark: "Dinâmico (Escuro)",
    force_quit: "Forçar Encerramento…",
    sleep: "Suspender",
    restart: "Reiniciar…",
    shutdown: "Desligar…",
    lock_screen: "Bloquear Tela",
    quit_mako_restore: "Encerrar Mako e Restaurar Barra do Windows",

    about_prefix: "Sobre",
    hide_prefix: "Ocultar",
    hide_others: "Ocultar Outros",
    show_all: "Mostrar Todos",
    quit_prefix: "Encerrar",

    new_finder_window: "Nova Janela do Finder",
    new_window: "Nova Janela",
    new_folder: "Nova Pasta",
    open: "Abrir…",
    save: "Salvar",
    print: "Imprimir…",
    get_info: "Obter Informações",
    close_window: "Fechar Janela",

    undo: "Desfazer",
    redo: "Refazer",
    cut: "Recortar",
    copy: "Copiar",
    paste: "Colar",
    select_all: "Selecionar Tudo",
    find: "Buscar…",

    as_icons: "Como Ícones",
    as_list: "Como Lista",
    as_columns: "Como Colunas",
    show_hidden_files: "Mostrar Arquivos Ocultos",
    refresh: "Atualizar",
    zoom_in: "Ampliar",
    zoom_out: "Reduzir",
    actual_size: "Tamanho Real",
    toggle_fullscreen: "Alternar Tela Cheia",

    go_recents: "Recentes",
    go_home: "Início",
    go_desktop: "Mesa",
    go_documents: "Documentos",
    go_downloads: "Downloads",
    go_pictures: "Imagens",
    go_music: "Música",
    go_this_pc: "Este Computador",
    go_terminal: "Terminal",

    minimize: "Minimizar",
    maximize_restore: "Maximizar / Restaurar",
    tile_left: "Ajustar à Esquerda",
    tile_right: "Ajustar à Direita",
    center_window: "Centralizar",
    bring_all_to_front: "Trazer Todas para Frente",

    app_help: "Ajuda do Aplicativo",
    mako_shortcuts: "Atalhos do Mako",
    mako_search: "Busca Universal…",

    battery_title: "Bateria",
    power_source_battery: "Fonte de energia: Bateria",
    power_source_ac: "Fonte de energia: Adaptador",
    charging: "Carregando",
    fully_charged: "Totalmente carregada",
    calculating_time: "Calculando tempo restante…",
    remaining_suffix: "restantes",
    power_mode_label: "Modo de Energia",
    power_saver: "Economia",
    power_balanced: "Equilibrado",
    power_performance: "Desempenho",

    wifi_title: "Wi-Fi",
    ethernet_connected: "Ethernet Conectada",
    disconnected: "Desconectado",
    connected: "Conectado",
    available_networks: "Redes Próximas",
    no_networks_found: "Nenhuma rede Wi-Fi encontrada",
    network_settings: "Configurações de Rede…",
    wifi_off: "Wi-Fi Desativado",

    search_placeholder: "Buscar apps, arquivos, pastas ou calcular…",
    search_calculator: "Calculadora",
    search_apps: "Aplicativos",
    search_folders: "Pastas",
    search_recent: "Recentes",
    search_copy_hint: "Enter para copiar",
    search_no_results: "Nenhum resultado encontrado",

    control_center_title: "Central de Controle",
    bluetooth: "Bluetooth",
    focus_dnd: "Foco",
    dnd_on: "Não Perturbe",
    dnd_off: "Desativado",
    on_label: "Ativado",
    off_label: "Desativado",
    display_brightness: "Tela",
    brightness_unavailable: "Brilho indisponível neste monitor",
    sound_volume: "Som",
    muted_label: "Silenciado",
    output_device: "Saída de Áudio",
    sound_settings: "Configurações de Som…",
    now_playing: "Reproduzindo",
    nothing_playing: "Nenhuma mídia em reprodução",

    today: "Hoje",
    notifications_agenda: "Notificações e Agenda",
    open_notifications: "Abrir Central de Notificações",
    open_calendar_settings: "Ajustes de Data e Hora…",

    version_label: "Versão",
    system_label: "Sistema",
    processor_label: "Processador",
    memory_label: "Memória",
    display_label: "Tela",
    close_btn: "Fechar",
    cancel_btn: "Cancelar",
    confirm_btn: "Confirmar",
    force_quit_title: "Forçar Encerramento de Aplicativos",
    force_quit_subtitle: "Selecione um aplicativo que não esteja respondendo:",
    force_quit_btn: "Forçar Encerramento",
    no_open_apps: "Nenhum aplicativo aberto no momento.",
    confirm_sleep_title: "Suspender o computador?",
    confirm_sleep_body: "A sessão atual será mantida na memória enquanto o sistema entra em suspensão.",
    confirm_restart_title: "Reiniciar o computador?",
    confirm_restart_body: "Todos os aplicativos abertos serão encerrados antes da reinicialização.",
    confirm_shutdown_title: "Desligar o computador?",
    confirm_shutdown_body: "Salve seus arquivos abertos antes de desligar o sistema.",
    prefs_title: "Preferências do Mako",
    prefs_section_bar: "Barra de Menu Superior",
    prefs_section_dock: "Dock e Sistema",
    prefs_section_theme: "Aparência",
    prefs_enable_bar: "Mostrar barra de menu superior",
    prefs_multi_monitor: "Mostrar em todos os monitores",
    prefs_fullscreen_hide: "Ocultar em aplicativos em tela cheia",
    prefs_battery_pct: "Mostrar porcentagem da bateria",
    prefs_clock_format: "Formato de hora",
    prefs_language: "Idioma",
    prefs_replace_taskbar: "Substituir barra de tarefas do Windows",
    prefs_autostart: "Iniciar Mako com o Windows",
    prefs_auto: "Automático",
    shortcuts_title: "Atalhos do Mako",
    dock_menu_preferences: "Preferências do Mako…",
    dock_menu_top_bar: "Barra Superior",
    dock_menu_replace_taskbar: "Substituir Barra de Tarefas",
    dock_menu_autostart: "Iniciar com o Windows",
    dock_menu_pin: "Fixar no Dock",
    dock_menu_unpin: "Remover do Dock",
    dock_menu_close: "Fechar Janela",
    dock_menu_quit: "Encerrar Mako",

    weekdays_short: ["Dom", "Seg", "Ter", "Qua", "Qui", "Sex", "Sáb"],
    weekdays_letter: ["D", "S", "T", "Q", "Q", "S", "S"],
    weekdays_full: [
        "Domingo",
        "Segunda-feira",
        "Terça-feira",
        "Quarta-feira",
        "Quinta-feira",
        "Sexta-feira",
        "Sábado",
    ],
    months_short: [
        "Jan", "Fev", "Mar", "Abr", "Mai", "Jun", "Jul", "Ago", "Set", "Out", "Nov", "Dez",
    ],
    months_full: [
        "Janeiro",
        "Fevereiro",
        "Março",
        "Abril",
        "Maio",
        "Junho",
        "Julho",
        "Agosto",
        "Setembro",
        "Outubro",
        "Novembro",
        "Dezembro",
    ],
};

pub const STRINGS_EN_US: UiStrings = UiStrings {
    lang: Language::EnUs,
    menu_file: "File",
    menu_edit: "Edit",
    menu_view: "View",
    menu_go: "Go",
    menu_window: "Window",
    menu_help: "Help",

    about_mako: "About Mako",
    mako_preferences: "Mako Preferences…",
    appearance: "Appearance",
    theme_light: "Light",
    theme_dark: "Dark",
    theme_dynamic_light: "Dynamic (Light)",
    theme_dynamic_dark: "Dynamic (Dark)",
    force_quit: "Force Quit…",
    sleep: "Sleep",
    restart: "Restart…",
    shutdown: "Shut Down…",
    lock_screen: "Lock Screen",
    quit_mako_restore: "Quit Mako & Restore Windows Taskbar",

    about_prefix: "About",
    hide_prefix: "Hide",
    hide_others: "Hide Others",
    show_all: "Show All",
    quit_prefix: "Quit",

    new_finder_window: "New Finder Window",
    new_window: "New Window",
    new_folder: "New Folder",
    open: "Open…",
    save: "Save",
    print: "Print…",
    get_info: "Get Info",
    close_window: "Close Window",

    undo: "Undo",
    redo: "Redo",
    cut: "Cut",
    copy: "Copy",
    paste: "Paste",
    select_all: "Select All",
    find: "Find…",

    as_icons: "as Icons",
    as_list: "as List",
    as_columns: "as Columns",
    show_hidden_files: "Show Hidden Files",
    refresh: "Refresh",
    zoom_in: "Zoom In",
    zoom_out: "Zoom Out",
    actual_size: "Actual Size",
    toggle_fullscreen: "Toggle Full Screen",

    go_recents: "Recents",
    go_home: "Home",
    go_desktop: "Desktop",
    go_documents: "Documents",
    go_downloads: "Downloads",
    go_pictures: "Pictures",
    go_music: "Music",
    go_this_pc: "This PC",
    go_terminal: "Terminal",

    minimize: "Minimize",
    maximize_restore: "Zoom / Restore",
    tile_left: "Tile Window to Left",
    tile_right: "Tile Window to Right",
    center_window: "Center Window",
    bring_all_to_front: "Bring All to Front",

    app_help: "Application Help",
    mako_shortcuts: "Mako Shortcuts",
    mako_search: "Universal Search…",

    battery_title: "Battery",
    power_source_battery: "Power Source: Battery",
    power_source_ac: "Power Source: Power Adapter",
    charging: "Charging",
    fully_charged: "Fully Charged",
    calculating_time: "Calculating time remaining…",
    remaining_suffix: "remaining",
    power_mode_label: "Power Mode",
    power_saver: "Power Saver",
    power_balanced: "Balanced",
    power_performance: "Performance",

    wifi_title: "Wi-Fi",
    ethernet_connected: "Ethernet Connected",
    disconnected: "Disconnected",
    connected: "Connected",
    available_networks: "Nearby Networks",
    no_networks_found: "No Wi-Fi networks found",
    network_settings: "Network Settings…",
    wifi_off: "Wi-Fi Off",

    search_placeholder: "Search apps, files, folders, or calculate…",
    search_calculator: "Calculator",
    search_apps: "Applications",
    search_folders: "Folders",
    search_recent: "Recents",
    search_copy_hint: "Enter to copy",
    search_no_results: "No matching results",

    control_center_title: "Control Center",
    bluetooth: "Bluetooth",
    focus_dnd: "Focus",
    dnd_on: "Do Not Disturb",
    dnd_off: "Off",
    on_label: "On",
    off_label: "Off",
    display_brightness: "Display",
    brightness_unavailable: "Brightness unavailable on this monitor",
    sound_volume: "Sound",
    muted_label: "Muted",
    output_device: "Audio Output",
    sound_settings: "Sound Settings…",
    now_playing: "Now Playing",
    nothing_playing: "Nothing Playing",

    today: "Today",
    notifications_agenda: "Notifications & Agenda",
    open_notifications: "Open Notification Center",
    open_calendar_settings: "Date & Time Settings…",

    version_label: "Version",
    system_label: "System",
    processor_label: "Processor",
    memory_label: "Memory",
    display_label: "Display",
    close_btn: "Close",
    cancel_btn: "Cancel",
    confirm_btn: "Confirm",
    force_quit_title: "Force Quit Applications",
    force_quit_subtitle: "Select an unresponsive application to terminate:",
    force_quit_btn: "Force Quit",
    no_open_apps: "No open applications.",
    confirm_sleep_title: "Put computer to sleep?",
    confirm_sleep_body: "Your session stays in memory while the system enters sleep mode.",
    confirm_restart_title: "Restart your computer?",
    confirm_restart_body: "All open applications will be closed before restarting.",
    confirm_shutdown_title: "Shut down your computer?",
    confirm_shutdown_body: "Make sure your open documents are saved before shutting down.",
    prefs_title: "Mako Preferences",
    prefs_section_bar: "Top Menu Bar",
    prefs_section_dock: "Dock & System",
    prefs_section_theme: "Appearance",
    prefs_enable_bar: "Show top menu bar",
    prefs_multi_monitor: "Show on all monitors",
    prefs_fullscreen_hide: "Auto-hide in full-screen apps",
    prefs_battery_pct: "Show battery percentage",
    prefs_clock_format: "Clock format",
    prefs_language: "Language",
    prefs_replace_taskbar: "Replace Windows taskbar",
    prefs_autostart: "Start Mako with Windows",
    prefs_auto: "Auto",
    shortcuts_title: "Mako Shortcuts",
    dock_menu_preferences: "Mako Preferences…",
    dock_menu_top_bar: "Top Menu Bar",
    dock_menu_replace_taskbar: "Replace Taskbar",
    dock_menu_autostart: "Start at Login",
    dock_menu_pin: "Pin to Dock",
    dock_menu_unpin: "Remove from Dock",
    dock_menu_close: "Close Window",
    dock_menu_quit: "Quit Mako",

    weekdays_short: ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"],
    weekdays_letter: ["S", "M", "T", "W", "T", "F", "S"],
    weekdays_full: [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ],
    months_short: [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ],
    months_full: [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ],
};

#[inline]
pub const fn ui_strings(lang: Language) -> &'static UiStrings {
    match lang {
        Language::PtBr => &STRINGS_PT_BR,
        Language::EnUs => &STRINGS_EN_US,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_locale_tags_and_preferences() {
        assert_eq!(Language::from_locale_tag("pt-BR"), Language::PtBr);
        assert_eq!(Language::from_locale_tag("pt_PT"), Language::PtBr);
        assert_eq!(Language::from_locale_tag("en-US"), Language::EnUs);
        assert_eq!(
            LanguagePreference::Auto.resolve(Language::PtBr),
            Language::PtBr
        );
        assert_eq!(
            LanguagePreference::EnUs.resolve(Language::PtBr),
            Language::EnUs
        );
        assert_eq!(ui_strings(Language::PtBr).menu_file, "Arquivo");
        assert_eq!(ui_strings(Language::EnUs).menu_file, "File");
    }
}
