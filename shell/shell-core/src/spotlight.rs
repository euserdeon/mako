//! Spotlight quick-command parsing and typed ecosystem actions.
//!
//! Pure, clock-free domain logic shared between Spotlight search (PR 2) and shell dispatch.
//! Supports natural English and Portuguese (PT-BR) quick timers, alarms, and calendar events
//! without colliding with calculator expressions or ordinary app/file queries.

use crate::appearance::{InterfaceTheme, SettingsPage};
use crate::calendar::clocks::format_duration;
use crate::calendar::{
    CalendarData, DEFAULT_QUICK_EVENT_MINUTES, Date, DateTime, ItemId, MAX_QUICK_EVENT_MINUTES,
    MAX_TIMER_DURATION_MS, MIN_TIMER_DURATION_MS, Runtime, Section, TimeOfDay, UpcomingEvent,
    active_timers, calendar_strings, next_timed_event, search_events,
};
use crate::converter::evaluate_conversion;
use crate::i18n::{Language, calculator_strings_in, fill, settings_strings, ui_strings};
use crate::menu_bar::{SpotlightItem, SpotlightItemKind, evaluate_calculator_expr, fuzzy_score};
use crate::policy::should_show_in_dock;
use crate::window::{WindowId, WindowInfo};

/// Structured executable action returned by Spotlight items and quick commands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpotlightAction {
    /// Launch an executable, shortcut, URL, or file path.
    LaunchTarget(String),
    /// Focus and bring an open top-level window to the foreground.
    FocusWindow(WindowId),
    /// Copy text (for example a calculator result) to the clipboard.
    CopyText(String),
    /// Create and immediately start a countdown timer in Mako Calendar.
    StartTimer { duration_ms: u64, label: String },
    /// Pause an active timer by id.
    PauseTimer { timer_id: ItemId },
    /// Resume a paused timer (or start an idle one) by id.
    ResumeTimer { timer_id: ItemId },
    /// Extend a running or paused timer by `extra_ms`.
    AddTimerTime { timer_id: ItemId, extra_ms: u64 },
    /// Reset a timer back to idle.
    ResetTimer { timer_id: ItemId },
    /// Remove a timer completely.
    RemoveTimer { timer_id: ItemId },
    /// Create and arm a one-shot alarm in Mako Calendar.
    CreateAlarm { time: TimeOfDay, label: String },
    /// Create a timed calendar event in Mako Calendar.
    CreateEvent {
        title: String,
        start: DateTime,
        duration_minutes: i64,
    },
    /// Open Mako Calendar directly on a sidebar section.
    OpenCalendarSection(Section),
    /// Open Mako Calendar focused on a specific event occurrence.
    OpenCalendarEvent { event_id: ItemId, date: Date },
    /// Open Mako Settings directly on a specific sidebar page.
    OpenSettingsPage(SettingsPage),
    /// Open Mako Activity Monitor.
    OpenActivityMonitor,
    /// Open Mako Media.
    OpenMediaPlayer,
    /// Open Mako Calculator preloaded with `expr`.
    OpenCalculator { expr: String },
    /// Open a folder directly inside Mako Finder.
    OpenFinderPath(String),
    /// Switch Mako's interface theme live.
    SetTheme(InterfaceTheme),
    /// Toggle Do Not Disturb / Focus Assist.
    ToggleDnd,
    /// Open the Empty Trash flow.
    EmptyTrash,
    /// Clear Mako's in-memory clipboard history.
    ClearClipboardHistory,
    /// Lock the Windows workstation.
    LockScreen,
    /// Open Mission Control.
    MissionControl,
    /// Open the emojis over the app in front.
    Emojis,
    /// Open what was copied over the app in front.
    Clipboard,
    /// Put the computer to sleep.
    Sleep,
}

/// Single ranked entry ready to render and execute in the Spotlight panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpotlightEntry {
    pub kind: SpotlightItemKind,
    pub title: String,
    pub subtitle: String,
    pub action: SpotlightAction,
    /// Optional semantic accent colour (`0xRRGGBB`, e.g. the event's calendar colour).
    pub accent_rgb: Option<u32>,
}

/// Formats a [`TimeOfDay`] in 24-hour (`14:30`) or 12-hour (`2:30 PM`) style.
pub fn format_wall_time(time: TimeOfDay, use_24h: bool) -> String {
    crate::i18n::format::format_clock_time(time.hour, time.minute, use_24h)
}

/// Formats a short human-readable date/time summary for a calendar occurrence relative to `now`.
pub fn format_event_when(
    ev: &UpcomingEvent,
    now: DateTime,
    lang: Language,
    use_24h: bool,
) -> String {
    let cal = calendar_strings(lang);
    let ui = ui_strings(lang);
    let day_label = if ev.start.date == now.date {
        cal.today.to_string()
    } else if ev.start.date == now.date.add_days(1) {
        cal.tomorrow.to_string()
    } else {
        let mo = ui.months_short[(ev.start.date.month.saturating_sub(1) as usize) % 12];
        crate::i18n::format::format_day_month(ev.start.date.day, mo, lang)
    };
    if ev.all_day {
        format!("{day_label} · {}", cal.all_day)
    } else {
        format!(
            "{day_label}, {}",
            format_wall_time(ev.start.time, use_24h)
        )
    }
}

/// Builds the ranked list of Spotlight results combining calculator, quick commands (timer,
/// alarm, event), active timers, calendar events, Mako Settings deep-links, quick system/Mako
/// actions, and the user's app/folder/recent-file catalog.
///
/// When `quick_actions` is `false`, restricts results to calculator + apps/folders/recent files.
#[allow(clippy::too_many_arguments)]
pub fn build_spotlight_results(
    query: &str,
    catalog: &[SpotlightItem],
    calendar: &CalendarData,
    runtime: &Runtime,
    now: DateTime,
    now_ms: u64,
    lang: Language,
    use_24h: bool,
    quick_actions: bool,
    limit: usize,
) -> Vec<SpotlightEntry> {
    if limit == 0 {
        return Vec::new();
    }
    let ui = ui_strings(lang);
    let cal = calendar_strings(lang);
    let trimmed = query.trim();
    let mut top: Vec<SpotlightEntry> = Vec::new();

    // 1. Calculator result always claims the top slot when a math expression evaluates.
    if let Some(calc) = evaluate_calculator_expr(trimmed) {
        top.push(SpotlightEntry {
            kind: SpotlightItemKind::Calculator,
            title: format!("= {calc}"),
            subtitle: format!("{}  •  {}", ui.search_calculator, ui.search_copy_hint),
            action: SpotlightAction::CopyText(calc),
            accent_rgb: None,
        });
        top.push(SpotlightEntry {
            kind: SpotlightItemKind::Calculator,
            title: calculator_strings_in(lang).app_name.to_string(),
            subtitle: trimmed.to_string(),
            action: SpotlightAction::OpenCalculator {
                expr: trimmed.to_string(),
            },
            accent_rgb: None,
        });
    } else if let Some(conv) = evaluate_conversion(trimmed) {
        // 1b. Unit & offline reference-rate currency converter (e.g. `30 c to f`, `100 usd to brl`).
        let prefix = if conv.is_approximate { "≈" } else { "=" };
        let category = if conv.is_approximate {
            ui.search_currency_approx
        } else {
            ui.search_converter
        };
        top.push(SpotlightEntry {
            kind: SpotlightItemKind::Converter,
            title: format!("{prefix} {}", conv.formatted_value),
            subtitle: format!(
                "{}  •  {}  •  {}",
                conv.expression, category, ui.search_copy_hint
            ),
            action: SpotlightAction::CopyText(conv.copy_value),
            accent_rgb: None,
        });
    }

    // 2. Natural quick command (timer / alarm / calendar event).
    if quick_actions && let Some(cmd) = parse_spotlight_command(trimmed, now) {
        match cmd {
            SpotlightCommand::StartTimer { duration_ms, label } => {
                let dur = format_duration(duration_ms, lang);
                let title = if label.is_empty() {
                    fill(ui.search_timer_start, &[&dur])
                } else {
                    fill(ui.search_timer_start_named, &[&dur, &label])
                };
                top.push(SpotlightEntry {
                    kind: SpotlightItemKind::Timer,
                    title,
                    subtitle: ui.search_timer_subtitle.to_string(),
                    action: SpotlightAction::StartTimer { duration_ms, label },
                    accent_rgb: None,
                });
            }
            SpotlightCommand::CreateAlarm { time, label } => {
                let when = format_wall_time(time, use_24h);
                let title = if label.is_empty() {
                    fill(ui.search_alarm_create, &[&when])
                } else {
                    fill(ui.search_alarm_create_named, &[&when, &label])
                };
                top.push(SpotlightEntry {
                    kind: SpotlightItemKind::Alarm,
                    title,
                    subtitle: ui.search_alarm_subtitle.to_string(),
                    action: SpotlightAction::CreateAlarm { time, label },
                    accent_rgb: None,
                });
            }
            SpotlightCommand::CreateEvent {
                title,
                start,
                duration_minutes,
            } => {
                let ev_stub = UpcomingEvent {
                    event_id: 0,
                    title: title.clone(),
                    location: String::new(),
                    color: 0,
                    start,
                    end: start.add_minutes(duration_minutes),
                    all_day: false,
                    minutes_until_start: now.minutes_until(start),
                };
                let when = format_event_when(&ev_stub, now, lang, use_24h);
                let dur_str = duration_minutes.to_string();
                top.push(SpotlightEntry {
                    kind: SpotlightItemKind::CalendarEvent,
                    title: fill(ui.search_event_create, &[&title]),
                    subtitle: fill(ui.search_event_subtitle, &[&when, &dur_str]),
                    action: SpotlightAction::CreateEvent {
                        title,
                        start,
                        duration_minutes,
                    },
                    accent_rgb: None,
                });
            }
        }
    }

    let timers = if quick_actions {
        active_timers(calendar, runtime, now_ms)
    } else {
        Vec::new()
    };

    // 3. Empty query: show glanceable live context (active timers + imminent/next event),
    //    followed by top catalog apps/folders without dumping all system actions.
    if trimmed.is_empty() {
        if quick_actions {
            for timer in timers.iter().take(2) {
                top.push(entry_for_live_timer(timer, ui, cal));
            }
            if let Some(next_ev) = next_timed_event(calendar, now, 12 * 60) {
                top.push(entry_for_calendar_event(&next_ev, now, lang, use_24h));
            }
        }
        for item in catalog {
            if top.len() >= limit {
                break;
            }
            if matches!(
                item.kind,
                SpotlightItemKind::OpenWindow | SpotlightItemKind::Clipboard
            ) {
                continue;
            }
            top.push(entry_for_catalog_item(item));
        }
        top.truncate(limit);
        return top;
    }

    // 3b. Dedicated clipboard browse prefix (`clip`, `cb`, `clipboard`, `copiado`, `clip <filter>`).
    if let Some(clip_filter) = parse_clipboard_browse_query(trimmed) {
        let clip_items: Vec<&SpotlightItem> = catalog
            .iter()
            .filter(|i| i.kind == SpotlightItemKind::Clipboard)
            .collect();
        if clip_filter.is_empty() {
            for item in &clip_items {
                if top.len() >= limit {
                    break;
                }
                top.push(entry_for_catalog_item(item));
            }
            if !clip_items.is_empty() && top.len() < limit {
                top.push(SpotlightEntry {
                    kind: SpotlightItemKind::Action,
                    title: ui.search_action_clear_clipboard.to_string(),
                    subtitle: ui.search_action_category.to_string(),
                    action: SpotlightAction::ClearClipboardHistory,
                    accent_rgb: None,
                });
            }
            if !top.is_empty() {
                top.truncate(limit);
                return top;
            }
        } else {
            let mut filtered: Vec<(i32, SpotlightEntry)> = Vec::new();
            for (idx, item) in clip_items.iter().enumerate() {
                let s1 = fuzzy_score(clip_filter, &item.title);
                let s2 = fuzzy_score(clip_filter, &item.target).map(|v| v - 100);
                if let Some(score) = s1.into_iter().chain(s2).max() {
                    // Slight MRU tie-breaker so newer clips win on equal fuzzy score.
                    filtered.push((score - idx as i32, entry_for_catalog_item(item)));
                }
            }
            filtered.sort_by_key(|b| std::cmp::Reverse(b.0));
            for (_, entry) in filtered.into_iter().take(limit.saturating_sub(top.len())) {
                top.push(entry);
            }
            top.truncate(limit);
            return top;
        }
    }

    // 4. Non-empty query: score active timers, calendar events, quick actions, Settings pages,
    //    and catalog items together.
    let mut scored: Vec<(i32, SpotlightEntry)> = Vec::new();
    let catalog_has_mako_calendar = catalog.iter().any(|item| {
        item.kind == SpotlightItemKind::App
            && item.target.to_ascii_lowercase().ends_with("mako-calendar.exe")
    });

    if quick_actions {
        for timer in &timers {
            let entry = entry_for_live_timer(timer, ui, cal);
            let kw = if timer.is_running() {
                "timer temporizador pause pausar"
            } else {
                "timer temporizador resume retomar"
            };
            let best = [
                fuzzy_score(trimmed, &entry.title),
                fuzzy_score(trimmed, kw).map(|s| s - 150),
            ]
            .into_iter()
            .flatten()
            .max();
            if let Some(score) = best {
                scored.push((score + 260, entry));
            }
        }

        for ev in search_events(calendar, trimmed, now, 30, 4) {
            let title_score = fuzzy_score(trimmed, &ev.title);
            let loc_score = if ev.location.is_empty() {
                None
            } else {
                fuzzy_score(trimmed, &ev.location).map(|s| s - 200)
            };
            if let Some(score) = title_score.into_iter().chain(loc_score).max() {
                scored.push((score + 180, entry_for_calendar_event(&ev, now, lang, use_24h)));
            }
        }

        for (entry, keywords) in builtin_ecosystem_entries(lang) {
            // Avoid duplicating Calendar across Quick Actions and the catalog when Mako Calendar
            // is already listed as an app (keep the sub-section deep links: Timers, Alarms, etc.).
            if catalog_has_mako_calendar
                && entry.action == SpotlightAction::OpenCalendarSection(Section::Calendar)
            {
                continue;
            }
            let best = [
                fuzzy_score(trimmed, &entry.title),
                fuzzy_score(trimmed, &entry.subtitle).map(|s| s - 350),
                fuzzy_score(trimmed, keywords).map(|s| s - 120),
            ]
            .into_iter()
            .flatten()
            .max();
            if let Some(score) = best {
                let bonus = match entry.kind {
                    SpotlightItemKind::Setting => 140,
                    SpotlightItemKind::Action => 130,
                    _ => 0,
                };
                scored.push((score + bonus, entry));
            }
        }
    }

    for item in catalog {
        let s1 = fuzzy_score(trimmed, &item.title);
        let s2 = match item.kind {
            SpotlightItemKind::Clipboard => fuzzy_score(trimmed, &item.target).map(|v| v - 150),
            SpotlightItemKind::OpenWindow => {
                // Match against the running app's name (the prefix before ` · `) at full weight
                // so typing an app's name (e.g. `discord`, `chrome`, `spotify`) ranks the already-
                // open window ahead of launching a new instance.
                let app_name = item
                    .subtitle
                    .split(" · ")
                    .next()
                    .unwrap_or(&item.subtitle);
                let app_score = fuzzy_score(trimmed, app_name);
                let sub_score = fuzzy_score(trimmed, &item.subtitle).map(|v| v - 250);
                app_score.into_iter().chain(sub_score).max()
            }
            _ => fuzzy_score(trimmed, &item.subtitle).map(|v| v - 400),
        };
        let best = match (s1, s2) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        if let Some(score) = best {
            let bonus = match item.kind {
                // Any solid title/app-name match on an already-open window takes priority over
                // launching a brand-new application instance (`fuzzy_score` max is 10_000).
                SpotlightItemKind::OpenWindow if score >= 2_500 => 12_000,
                SpotlightItemKind::OpenWindow => 320,
                SpotlightItemKind::App => 120,
                SpotlightItemKind::Tool => 100,
                SpotlightItemKind::Folder => 80,
                SpotlightItemKind::Clipboard => 60,
                _ => 0,
            };
            scored.push((score + bonus, entry_for_catalog_item(item)));
        }
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.title.cmp(&b.1.title)));
    let mut seen_actions: Vec<SpotlightAction> = top.iter().map(|e| e.action.clone()).collect();
    for (_, entry) in scored {
        if top.len() >= limit {
            break;
        }
        if seen_actions.contains(&entry.action) {
            continue;
        }
        seen_actions.push(entry.action.clone());
        top.push(entry);
    }
    top.truncate(limit);
    top
}

fn entry_for_live_timer(
    timer: &crate::calendar::LiveTimer,
    ui: &crate::i18n::UiStrings,
    cal: &crate::calendar::CalendarStrings,
) -> SpotlightEntry {
    let rem = timer.formatted_remaining();
    let title = if timer.label.is_empty() {
        format!("{} · {rem}", cal.timer)
    } else {
        format!("{} · {rem}", timer.label)
    };
    let (status, hint, action) = if timer.is_running() {
        (
            fill(ui.search_timer_running, &[&rem]),
            ui.search_timer_pause_hint,
            SpotlightAction::PauseTimer { timer_id: timer.id },
        )
    } else {
        (
            fill(ui.search_timer_paused, &[&rem]),
            ui.search_timer_resume_hint,
            SpotlightAction::ResumeTimer { timer_id: timer.id },
        )
    };
    SpotlightEntry {
        kind: SpotlightItemKind::Timer,
        title,
        subtitle: format!("{status}  •  {hint}"),
        action,
        accent_rgb: None,
    }
}

fn entry_for_calendar_event(
    ev: &UpcomingEvent,
    now: DateTime,
    lang: Language,
    use_24h: bool,
) -> SpotlightEntry {
    let ui = ui_strings(lang);
    let when = format_event_when(ev, now, lang, use_24h);
    let subtitle = if ev.location.is_empty() {
        fill(ui.search_event_open_hint, &[&when])
    } else {
        format!("{} · {}", fill(ui.search_event_open_hint, &[&when]), ev.location)
    };
    SpotlightEntry {
        kind: SpotlightItemKind::CalendarEvent,
        title: ev.title.clone(),
        subtitle,
        action: SpotlightAction::OpenCalendarEvent {
            event_id: ev.event_id,
            date: ev.start.date,
        },
        accent_rgb: Some(ev.color & 0x00FF_FFFF),
    }
}

fn entry_for_catalog_item(item: &SpotlightItem) -> SpotlightEntry {
    let action = match item.kind {
        SpotlightItemKind::Calculator
        | SpotlightItemKind::Converter
        | SpotlightItemKind::Clipboard => SpotlightAction::CopyText(item.target.clone()),
        SpotlightItemKind::Folder => SpotlightAction::OpenFinderPath(item.target.clone()),
        SpotlightItemKind::OpenWindow => {
            if let Ok(raw) = item.target.parse::<u64>() {
                SpotlightAction::FocusWindow(WindowId(raw))
            } else {
                SpotlightAction::LaunchTarget(item.target.clone())
            }
        }
        SpotlightItemKind::App
            if item.target.to_ascii_lowercase().ends_with("mako-calendar.exe") =>
        {
            SpotlightAction::OpenCalendarSection(Section::Calendar)
        }
        SpotlightItemKind::App
            if item.target.to_ascii_lowercase().ends_with("mako-activity.exe") =>
        {
            SpotlightAction::OpenActivityMonitor
        }
        SpotlightItemKind::App
            if item.target.to_ascii_lowercase().ends_with("mako-media.exe") =>
        {
            SpotlightAction::OpenMediaPlayer
        }
        _ => SpotlightAction::LaunchTarget(item.target.clone()),
    };
    SpotlightEntry {
        kind: item.kind,
        title: item.title.clone(),
        subtitle: item.subtitle.clone(),
        action,
        accent_rgb: None,
    }
}

/// Converts currently open top-level desktop windows into searchable Spotlight catalog items.
///
/// Filters out shell/tool windows via [`should_show_in_dock`] and skips blank titles so Spotlight
/// surfaces only real user windows that can be restored and focused directly.
pub fn build_open_window_spotlight_items(
    windows: &[WindowInfo],
    shell_pid: u32,
    lang: Language,
) -> Vec<SpotlightItem> {
    let ui = ui_strings(lang);
    let mut items = Vec::new();
    for w in windows {
        if !should_show_in_dock(w, shell_pid) {
            continue;
        }
        let title = w.title.trim();
        if title.is_empty() {
            continue;
        }
        let app_name = w.app_name();
        let subtitle = if w.is_minimized {
            format!(
                "{app_name} · {} · {}",
                ui.search_open_window, ui.switcher_minimized
            )
        } else {
            format!("{app_name} · {}", ui.search_open_window)
        };
        items.push(SpotlightItem {
            kind: SpotlightItemKind::OpenWindow,
            title: title.to_string(),
            subtitle,
            target: w.id.0.to_string(),
        });
    }
    items
}

fn builtin_ecosystem_entries(lang: Language) -> Vec<(SpotlightEntry, &'static str)> {
    let ui = ui_strings(lang);
    let set = settings_strings(lang);
    let mut entries = Vec::with_capacity(16);

    // Settings deep-links (every sidebar page).
    for (page, kw) in [
        (
            SettingsPage::General,
            "settings preferences ajustes geral general language idioma",
        ),
        (
            SettingsPage::Defaults,
            "settings preferences ajustes default apps padrao explorer finder win+e task manager gerenciador tarefas activity monitor",
        ),
        (
            SettingsPage::Appearance,
            "settings preferences ajustes appearance aparencia theme tema glass vidro accent cor",
        ),
        (
            SettingsPage::DesktopDock,
            "settings preferences ajustes dock desktop mesa hud switcher alt tab genie animacao",
        ),
        (
            SettingsPage::Launcher,
            "settings preferences ajustes launcher start iniciar menu apps abas tabs cards cartoes tecla windows",
        ),
        (
            SettingsPage::MenuBar,
            "settings preferences ajustes menu bar barra menus clock relogio tray bandeja bateria",
        ),
        (
            SettingsPage::Island,
            "settings preferences ajustes dynamic island ilha dinamica notch entalhe notificacoes notifications",
        ),
        (
            SettingsPage::Spotlight,
            "settings preferences ajustes spotlight search busca hotkey atalho clipboard",
        ),
        (
            SettingsPage::Wallpaper,
            "settings preferences ajustes wallpaper papel parede fundo background",
        ),
    ] {
        entries.push((
            SpotlightEntry {
                kind: SpotlightItemKind::Setting,
                title: page.title(set).to_string(),
                subtitle: ui.search_settings_category.to_string(),
                action: SpotlightAction::OpenSettingsPage(page),
                accent_rgb: None,
            },
            kw,
        ));
    }

    // Calendar section deep-links.
    for (section, title, kw) in [
        (
            Section::Calendar,
            ui.search_action_open_calendar,
            "calendar calendario agenda events eventos",
        ),
        (
            Section::Timer,
            ui.search_action_open_timers,
            "timer timers temporizador countdown",
        ),
        (
            Section::Alarms,
            ui.search_action_open_alarms,
            "alarm alarms alarme alarmes despertador",
        ),
        (
            Section::Stopwatch,
            ui.search_action_open_stopwatch,
            "stopwatch cronometro lap volta",
        ),
        (
            Section::WorldClock,
            ui.search_action_open_world_clock,
            "world clock relogio mundial timezone fuso",
        ),
    ] {
        entries.push((
            SpotlightEntry {
                kind: SpotlightItemKind::Action,
                title: title.to_string(),
                subtitle: ui.search_action_category.to_string(),
                action: SpotlightAction::OpenCalendarSection(section),
                accent_rgb: None,
            },
            kw,
        ));
    }

    // Activity Monitor quick action.
    entries.push((
        SpotlightEntry {
            kind: SpotlightItemKind::Action,
            title: ui.search_action_open_activity_monitor.to_string(),
            subtitle: ui.search_action_category.to_string(),
            action: SpotlightAction::OpenActivityMonitor,
            accent_rgb: None,
        },
        "activity monitor monitor de atividade task manager gerenciador de tarefas cpu memory processos",
    ));

    // Quick Mako & System actions.
    for (title, action, kw) in [
        (
            ui.search_action_light_mode,
            SpotlightAction::SetTheme(InterfaceTheme::Light),
            "light mode tema claro appearance aparencia",
        ),
        (
            ui.search_action_dark_mode,
            SpotlightAction::SetTheme(InterfaceTheme::Dark),
            "dark mode tema escuro appearance aparencia",
        ),
        (
            ui.search_action_auto_mode,
            SpotlightAction::SetTheme(InterfaceTheme::Auto),
            "auto theme tema automatico system sistema",
        ),
        (
            ui.search_action_toggle_dnd,
            SpotlightAction::ToggleDnd,
            "dnd do not disturb focus nao perturbe foco",
        ),
        (
            ui.search_action_empty_trash,
            SpotlightAction::EmptyTrash,
            "empty trash recycle bin esvaziar lixeira",
        ),
        (
            ui.search_action_clear_clipboard,
            SpotlightAction::ClearClipboardHistory,
            "clear clipboard history limpar historico area transferencia",
        ),
        (
            ui.search_action_lock_screen,
            SpotlightAction::LockScreen,
            "lock screen workstation bloquear tela",
        ),
        (
            ui.search_action_sleep,
            SpotlightAction::Sleep,
            "sleep suspend suspender dormir",
        ),
        (
            ui.search_action_mission_control,
            SpotlightAction::MissionControl,
            "mission control expose exposé windows janelas todas all spaces desktop mesa",
        ),
        (
            ui.search_clipboard_category,
            SpotlightAction::Clipboard,
            "clipboard history copies paste historico area de transferencia copiados colar portapapeles presse-papiers zwischenablage appunti",
        ),
        (
            ui.emoji_title,
            SpotlightAction::Emojis,
            "emoji emojis emoticon smiley symbols simbolos carinha figurinha symbole simboli symboles",
        ),
    ] {
        entries.push((
            SpotlightEntry {
                kind: SpotlightItemKind::Action,
                title: title.to_string(),
                subtitle: ui.search_action_category.to_string(),
                action,
                accent_rgb: None,
            },
            kw,
        ));
    }

    entries
}

/// Recognizes dedicated clipboard-browse queries (`clip`, `cb`, `clipboard`, `copiado`,
/// `clip <filter>`, `cb <filter>`, etc.) and returns the optional sub-filter text.
fn parse_clipboard_browse_query(trimmed: &str) -> Option<&str> {
    let lower = trimmed.to_lowercase();
    for kw in [
        "clipboard",
        "clip",
        "cb",
        "copiado",
        "copiados",
        "área de transferência",
        "area de transferencia",
    ] {
        if lower == kw {
            return Some("");
        }
        if let Some(rest) = lower.strip_prefix(kw)
            && rest.starts_with(char::is_whitespace)
        {
            let offset = trimmed.len().saturating_sub(rest.len());
            return Some(trimmed.get(offset..).unwrap_or("").trim());
        }
    }
    None
}

/// Natural-language quick command recognized from the Spotlight search bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpotlightCommand {
    StartTimer { duration_ms: u64, label: String },
    CreateAlarm { time: TimeOfDay, label: String },
    CreateEvent {
        title: String,
        start: DateTime,
        duration_minutes: i64,
    },
}

impl SpotlightCommand {
    pub fn into_action(self) -> SpotlightAction {
        match self {
            Self::StartTimer { duration_ms, label } => {
                SpotlightAction::StartTimer { duration_ms, label }
            }
            Self::CreateAlarm { time, label } => SpotlightAction::CreateAlarm { time, label },
            Self::CreateEvent {
                title,
                start,
                duration_minutes,
            } => SpotlightAction::CreateEvent {
                title,
                start,
                duration_minutes,
            },
        }
    }
}

/// Parses a Spotlight query into a quick timer, alarm, or calendar event command.
///
/// Examples:
/// - Timers: `"timer 10m"`, `"timer 1h 30m focus"`, `"timer 1:30 tea"`, `"temporizador 5m"`,
///   `"25m pomodoro"`, `"90s"`.
/// - Alarms: `"alarm 7:30"`, `"alarme 07:30 acordar"`, `"alarm 8pm gym"`, `"alarme 14h30 reunião"`.
/// - Events: `"event 15:00 Daily"`, `"evento 14:30 Dentista 45m"`, `"evento amanhã 9h Sync"`.
pub fn parse_spotlight_command(query: &str, now: DateTime) -> Option<SpotlightCommand> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some((keyword, rest)) = split_first_word(trimmed) {
        let lower = keyword.to_lowercase();
        if matches!(lower.as_str(), "timer" | "temporizador" | "contagem") {
            return parse_timer_body(rest);
        }
        if matches!(lower.as_str(), "alarm" | "alarme" | "despertador") {
            return parse_alarm_body(rest);
        }
        if matches!(lower.as_str(), "event" | "evento" | "agendar") {
            return parse_event_body(rest, now);
        }
    }

    // Bare duration shorthand ("5m", "10 min café", "1h30m foco"), but never hijack math.
    if evaluate_calculator_expr(trimmed).is_none()
        && let Some((duration_ms, rest)) = parse_duration_prefix(trimmed)
    {
        return Some(SpotlightCommand::StartTimer {
            duration_ms,
            label: clean_label(rest),
        });
    }

    None
}

fn parse_timer_body(body: &str) -> Option<SpotlightCommand> {
    let body = strip_leading_preposition(body.trim());
    if body.is_empty() {
        return None;
    }
    let (duration_ms, rest) =
        parse_colon_duration_prefix(body).or_else(|| parse_duration_prefix(body))?;
    Some(SpotlightCommand::StartTimer {
        duration_ms,
        label: clean_label(rest),
    })
}

fn parse_alarm_body(body: &str) -> Option<SpotlightCommand> {
    let body = strip_leading_preposition(body.trim());
    if body.is_empty() {
        return None;
    }
    let (time, rest) = parse_time_prefix(body)?;
    Some(SpotlightCommand::CreateAlarm {
        time,
        label: clean_label(rest),
    })
}

fn parse_event_body(body: &str, now: DateTime) -> Option<SpotlightCommand> {
    let mut rest = body.trim();
    if rest.is_empty() {
        return None;
    }
    let mut day_offset: Option<i64> = None;
    if let Some((word, after)) = split_first_word(rest) {
        match word.to_lowercase().as_str() {
            "today" | "hoje" => {
                day_offset = Some(0);
                rest = after.trim_start();
            }
            "tomorrow" | "amanha" | "amanhã" => {
                day_offset = Some(1);
                rest = after.trim_start();
            }
            _ => {}
        }
    }
    rest = strip_leading_preposition(rest);
    let (time, after_time) = parse_time_prefix(rest)?;
    let (title, duration_minutes) = split_trailing_duration(after_time.trim());
    let title = clean_label(title);
    if title.is_empty() {
        return None;
    }
    let date = match day_offset {
        Some(offset) => now.date.add_days(offset),
        None => {
            if time > now.time {
                now.date
            } else {
                now.date.add_days(1)
            }
        }
    };
    Some(SpotlightCommand::CreateEvent {
        title,
        start: DateTime { date, time },
        duration_minutes,
    })
}

/// If `text` has at least two whitespace-separated parts and its final token is a standalone
/// duration (e.g. `"Dentist 45m"`), extracts `(title_without_duration, minutes)`.
fn split_trailing_duration(text: &str) -> (&str, i64) {
    if let Some(last_ws) = text.rfind(char::is_whitespace) {
        let head = text[..last_ws].trim();
        let tail = text[last_ws..].trim();
        if !head.is_empty()
            && let Some((ms, leftover)) = parse_duration_prefix(tail)
            && leftover.trim().is_empty()
        {
            let mins = ms.div_ceil(60_000) as i64;
            if (1..=MAX_QUICK_EVENT_MINUTES).contains(&mins) {
                return (head, mins);
            }
        }
    }
    (text, DEFAULT_QUICK_EVENT_MINUTES)
}

fn split_first_word(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start();
    if s.is_empty() {
        return None;
    }
    match s.find(char::is_whitespace) {
        Some(idx) => Some((&s[..idx], s[idx..].trim_start())),
        None => Some((s, "")),
    }
}

fn strip_leading_preposition(s: &str) -> &str {
    if let Some((word, rest)) = split_first_word(s)
        && !rest.is_empty()
        && matches!(
            word.to_lowercase().as_str(),
            "for" | "at" | "de" | "para" | "as" | "às"
        )
    {
        return rest;
    }
    s
}

fn clean_label(s: &str) -> String {
    s.trim()
        .trim_start_matches(['-', ':', '–', '—'])
        .trim()
        .to_string()
}

/// Parses a `MM:SS` or `HH:MM:SS` timer duration prefix (used after an explicit timer keyword).
pub fn parse_colon_duration_prefix(input: &str) -> Option<(u64, &str)> {
    let (token, rest) = split_first_word(input)?;
    if !token.contains(':') {
        return None;
    }
    let parts: Vec<&str> = token.split(':').collect();
    if parts.len() != 2 && parts.len() != 3 {
        return None;
    }
    let nums: Option<Vec<u64>> = parts
        .iter()
        .map(|p| {
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                None
            } else {
                p.parse::<u64>().ok()
            }
        })
        .collect();
    let nums = nums?;
    let total_secs = match nums.as_slice() {
        [m, s] if *s < 60 => m.checked_mul(60)?.checked_add(*s)?,
        [h, m, s] if *m < 60 && *s < 60 => h
            .checked_mul(3_600)?
            .checked_add(m.checked_mul(60)?)?
            .checked_add(*s)?,
        _ => return None,
    };
    let ms = total_secs.checked_mul(1_000)?;
    if !(MIN_TIMER_DURATION_MS..=MAX_TIMER_DURATION_MS).contains(&ms) {
        return None;
    }
    Some((ms, rest))
}

/// Parses one or more duration components at the start of `input` (e.g. `"1h 30m"`, `"25m foco"`,
/// `"90 seg"`), returning `(duration_ms, remaining_text)`.
pub fn parse_duration_prefix(input: &str) -> Option<(u64, &str)> {
    let mut cursor = input.trim_start();
    let mut total_ms: u64 = 0;
    let mut matched_any = false;

    while !cursor.is_empty() {
        let Some((amount, after_num)) = take_ascii_u64(cursor) else {
            break;
        };
        let after_ws = after_num.trim_start();
        let Some((unit_word, after_unit)) = take_ascii_alpha(after_ws) else {
            break;
        };
        let Some(unit_ms) = unit_to_ms(unit_word) else {
            break;
        };
        // Next character after unit must be whitespace, punctuation separator, or a new digit
        // (for compact forms like "1h30m"), never part of a longer word.
        let part_ms = amount.checked_mul(unit_ms)?;
        total_ms = total_ms.checked_add(part_ms)?;
        matched_any = true;
        cursor = after_unit.trim_start();
        // Allow optional connector "e"/"and" between compound duration parts ("1h e 30m").
        if let Some((word, after_conn)) = split_first_word(cursor)
            && matches!(word.to_lowercase().as_str(), "e" | "and")
            && parse_duration_component_ahead(after_conn)
        {
            cursor = after_conn;
        }
    }

    if !matched_any || !(MIN_TIMER_DURATION_MS..=MAX_TIMER_DURATION_MS).contains(&total_ms) {
        return None;
    }
    Some((total_ms, cursor))
}

fn parse_duration_component_ahead(s: &str) -> bool {
    let Some((_, after_num)) = take_ascii_u64(s.trim_start()) else {
        return false;
    };
    let Some((unit, _)) = take_ascii_alpha(after_num.trim_start()) else {
        return false;
    };
    unit_to_ms(unit).is_some()
}

fn take_ascii_u64(s: &str) -> Option<(u64, &str)> {
    let digits_len = s.bytes().take_while(u8::is_ascii_digit).count();
    if digits_len == 0 {
        return None;
    }
    let val = s[..digits_len].parse::<u64>().ok()?;
    Some((val, &s[digits_len..]))
}

fn take_ascii_alpha(s: &str) -> Option<(&str, &str)> {
    let len = s.bytes().take_while(u8::is_ascii_alphabetic).count();
    if len == 0 {
        return None;
    }
    Some((&s[..len], &s[len..]))
}

fn unit_to_ms(unit: &str) -> Option<u64> {
    match unit.to_ascii_lowercase().as_str() {
        "s" | "sec" | "secs" | "second" | "seconds" | "seg" | "segs" | "segundo" | "segundos" => {
            Some(1_000)
        }
        "m" | "min" | "mins" | "minute" | "minutes" | "minuto" | "minutos" => Some(60_000),
        "h" | "hr" | "hrs" | "hour" | "hours" | "hora" | "horas" => Some(3_600_000),
        _ => None,
    }
}

/// Parses a wall-clock time prefix (`7:30`, `14:05`, `8pm`, `7:30 am`, `14h30`, `7h`), returning
/// `(TimeOfDay, remaining_text)`.
pub fn parse_time_prefix(input: &str) -> Option<(TimeOfDay, &str)> {
    let s = input.trim_start();
    let (raw_hour, after_hour) = take_ascii_u64(s)?;
    if raw_hour > 23 {
        return None;
    }
    let mut hour = raw_hour as u8;
    let mut minute: u8 = 0;
    let mut cursor = after_hour;
    let mut has_explicit_sep = false;

    if let Some(after_colon) = cursor.strip_prefix(':') {
        let (m, after_min) = take_ascii_u64(after_colon)?;
        if m > 59 {
            return None;
        }
        minute = m as u8;
        cursor = after_min;
        has_explicit_sep = true;
    } else if let Some(after_h) = cursor
        .strip_prefix('h')
        .or_else(|| cursor.strip_prefix('H'))
    {
        // Only treat `h` as Portuguese time separator if followed by whitespace, end, or 2 digits.
        if let Some((m, after_min)) = take_ascii_u64(after_h) {
            if m > 59 {
                return None;
            }
            // Reject "1h30m" which is a duration, not a wall-clock time.
            if after_min
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_alphabetic())
            {
                return None;
            }
            minute = m as u8;
            cursor = after_min;
            has_explicit_sep = true;
        } else if after_h.is_empty() || after_h.starts_with(char::is_whitespace) {
            cursor = after_h;
            has_explicit_sep = true;
        } else {
            return None;
        }
    }

    // Optional `am` / `pm` suffix (attached or separated by whitespace).
    let after_ws = cursor.trim_start();
    let mut saw_ampm = false;
    if let Some((suffix, after_suffix)) = take_ascii_alpha(after_ws) {
        let lower = suffix.to_ascii_lowercase();
        if lower == "am" || lower == "pm" {
            // Ensure suffix isn't followed immediately by another letter/digit.
            if after_suffix.is_empty() || after_suffix.starts_with(char::is_whitespace) {
                if hour == 0 || hour > 12 {
                    return None;
                }
                hour = match (hour, lower.as_str()) {
                    (12, "am") => 0,
                    (12, "pm") => 12,
                    (h, "pm") => h + 12,
                    (h, _) => h,
                };
                cursor = after_suffix;
                saw_ampm = true;
            }
        }
    }

    if !has_explicit_sep && !saw_ampm {
        return None;
    }
    if !cursor.is_empty() && !cursor.starts_with(char::is_whitespace) {
        return None;
    }

    Some((TimeOfDay::new(hour, minute), cursor.trim_start()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> DateTime {
        Date::new(2026, 12, 13).at(10, 0)
    }

    #[test]
    fn parses_explicit_and_shorthand_timers_in_en_and_pt() {
        assert_eq!(
            parse_spotlight_command("timer 10m", now()),
            Some(SpotlightCommand::StartTimer {
                duration_ms: 600_000,
                label: String::new(),
            })
        );
        assert_eq!(
            parse_spotlight_command("temporizador 1h 30m foco profundo", now()),
            Some(SpotlightCommand::StartTimer {
                duration_ms: 5_400_000,
                label: "foco profundo".into(),
            })
        );
        assert_eq!(
            parse_spotlight_command("timer 1:30 café", now()),
            Some(SpotlightCommand::StartTimer {
                duration_ms: 90_000,
                label: "café".into(),
            })
        );
        assert_eq!(
            parse_spotlight_command("25m pomodoro", now()),
            Some(SpotlightCommand::StartTimer {
                duration_ms: 1_500_000,
                label: "pomodoro".into(),
            })
        );
        assert_eq!(
            parse_spotlight_command("1h e 15 min macarrão", now()),
            Some(SpotlightCommand::StartTimer {
                duration_ms: 4_500_000,
                label: "macarrão".into(),
            })
        );
    }

    #[test]
    fn does_not_misparse_math_or_app_names_as_timers() {
        assert_eq!(parse_spotlight_command("5", now()), None);
        assert_eq!(parse_spotlight_command("2 + 2", now()), None);
        assert_eq!(parse_spotlight_command("10 * 5", now()), None);
        assert_eq!(parse_spotlight_command("firefox", now()), None);
        assert_eq!(parse_spotlight_command("timer 0m", now()), None);
        assert_eq!(parse_spotlight_command("timer 25h", now()), None);
    }

    #[test]
    fn parses_alarms_in_24h_12h_and_pt_h_notation() {
        assert_eq!(
            parse_spotlight_command("alarm 7:30", now()),
            Some(SpotlightCommand::CreateAlarm {
                time: TimeOfDay::new(7, 30),
                label: String::new(),
            })
        );
        assert_eq!(
            parse_spotlight_command("alarme às 14h30 reunião", now()),
            Some(SpotlightCommand::CreateAlarm {
                time: TimeOfDay::new(14, 30),
                label: "reunião".into(),
            })
        );
        assert_eq!(
            parse_spotlight_command("alarm 8 pm gym", now()),
            Some(SpotlightCommand::CreateAlarm {
                time: TimeOfDay::new(20, 0),
                label: "gym".into(),
            })
        );
        assert_eq!(
            parse_spotlight_command("despertador 7h acordar", now()),
            Some(SpotlightCommand::CreateAlarm {
                time: TimeOfDay::new(7, 0),
                label: "acordar".into(),
            })
        );
        assert_eq!(parse_spotlight_command("alarm 13pm", now()), None);
        assert_eq!(parse_spotlight_command("alarm 25:00", now()), None);
    }

    #[test]
    fn parses_quick_events_with_day_rollover_and_optional_duration() {
        // 15:00 is ahead of 10:00 -> scheduled today with default 60m duration.
        assert_eq!(
            parse_spotlight_command("event 15:00 Design Review", now()),
            Some(SpotlightCommand::CreateEvent {
                title: "Design Review".into(),
                start: Date::new(2026, 12, 13).at(15, 0),
                duration_minutes: 60,
            })
        );
        // 09:00 already passed at 10:00 -> rolls over to tomorrow; explicit 30m duration.
        assert_eq!(
            parse_spotlight_command("evento 9h Standup 30m", now()),
            Some(SpotlightCommand::CreateEvent {
                title: "Standup".into(),
                start: Date::new(2026, 12, 14).at(9, 0),
                duration_minutes: 30,
            })
        );
        // Explicit tomorrow in PT-BR.
        assert_eq!(
            parse_spotlight_command("evento amanhã 14h30 Dentista 45m", now()),
            Some(SpotlightCommand::CreateEvent {
                title: "Dentista".into(),
                start: Date::new(2026, 12, 14).at(14, 30),
                duration_minutes: 45,
            })
        );
        // Missing title should not emit an empty event.
        assert_eq!(parse_spotlight_command("evento 15:00", now()), None);
    }

    #[test]
    fn spotlight_results_surface_live_timers_events_commands_and_actions() {
        let mut cal = CalendarData::default();
        let runtime = Runtime::default();
        let now = now();
        let now_ms = 2_000_000;
        let timer_id = cal.start_quick_timer(300_000, "Coffee".into(), now_ms);
        let event_id = cal.create_quick_event("Sprint Planning".into(), now.date.at(11, 0), 60, Language::EnUs);
        let catalog = vec![SpotlightItem {
            kind: SpotlightItemKind::App,
            title: "Firefox".into(),
            subtitle: "Applications".into(),
            target: "firefox.exe".into(),
        }];

        // Empty query surfaces active timer, upcoming event, and catalog apps.
        let empty = build_spotlight_results("", &catalog, &cal, &runtime, now, now_ms + 5_000, Language::EnUs, true, true, 7);
        assert_eq!(empty[0].action, SpotlightAction::PauseTimer { timer_id });
        assert_eq!(
            empty[1].action,
            SpotlightAction::OpenCalendarEvent {
                event_id,
                date: now.date,
            }
        );
        assert_eq!(empty[2].action, SpotlightAction::LaunchTarget("firefox.exe".into()));

        // Quick timer command claims top slot.
        let quick = build_spotlight_results("10m tea", &catalog, &cal, &runtime, now, now_ms, Language::EnUs, true, true, 7);
        assert_eq!(
            quick[0].action,
            SpotlightAction::StartTimer {
                duration_ms: 600_000,
                label: "tea".into(),
            }
        );

        // When quick_actions is disabled, timers, events and commands are suppressed cleanly.
        let classic = build_spotlight_results("10m tea", &catalog, &cal, &runtime, now, now_ms, Language::EnUs, true, false, 7);
        assert!(classic.is_empty());
        let classic_empty = build_spotlight_results("", &catalog, &cal, &runtime, now, now_ms, Language::EnUs, true, false, 7);
        assert_eq!(classic_empty.len(), 1);
        assert_eq!(classic_empty[0].action, SpotlightAction::LaunchTarget("firefox.exe".into()));

        // Calendar event search matches Sprint Planning.
        let evs = build_spotlight_results("sprint", &catalog, &cal, &runtime, now, now_ms, Language::EnUs, true, true, 7);
        assert!(evs.iter().any(|e| matches!(e.action, SpotlightAction::OpenCalendarEvent { event_id: id, .. } if id == event_id)));

        // Settings deep-link and quick actions work in both EN and PT-BR.
        let pt_dark = build_spotlight_results("escuro", &catalog, &cal, &runtime, now, now_ms, Language::PtBr, true, true, 7);
        assert!(pt_dark.iter().any(|e| e.action == SpotlightAction::SetTheme(InterfaceTheme::Dark)));

        let menubar = build_spotlight_results("menu bar", &catalog, &cal, &runtime, now, now_ms, Language::EnUs, true, true, 7);
        assert!(menubar.iter().any(|e| e.action == SpotlightAction::OpenSettingsPage(SettingsPage::MenuBar)));

        let defaults_en = build_spotlight_results("default apps", &catalog, &cal, &runtime, now, now_ms, Language::EnUs, true, true, 7);
        assert!(defaults_en.iter().any(|e| e.action == SpotlightAction::OpenSettingsPage(SettingsPage::Defaults)));

        let defaults_pt = build_spotlight_results("apps padrao", &catalog, &cal, &runtime, now, now_ms, Language::PtBr, true, true, 7);
        assert!(defaults_pt.iter().any(|e| e.action == SpotlightAction::OpenSettingsPage(SettingsPage::Defaults)));
    }

    #[test]
    fn spotlight_surfaces_unit_and_currency_conversions_and_open_windows() {
        let cal = CalendarData::default();
        let runtime = Runtime::default();
        let now = now();
        let windows = vec![
            WindowInfo {
                id: WindowId(77),
                app_id: "code".into(),
                exe_path: r"C:\Apps\VSCode\Code.exe".into(),
                title: "spotlight.rs — mako".into(),
                class_name: "Chrome_WidgetWin_1".into(),
                pid: 1001,
                is_visible: true,
                is_minimized: false,
                is_focused: true,
                is_tool_window: false,
                is_app_window: false,
                is_cloaked: false,
                has_owner: false,
                is_no_activate: false,
                is_bare_popup: false,
                is_topmost: false,
            },
            WindowInfo {
                id: WindowId(88),
                app_id: "discord".into(),
                exe_path: r"C:\Apps\Discord\Discord.exe".into(),
                title: "#general — Discord".into(),
                class_name: "Chrome_WidgetWin_1".into(),
                pid: 1002,
                is_visible: true,
                is_minimized: true,
                is_focused: false,
                is_tool_window: false,
                is_app_window: false,
                is_cloaked: false,
                has_owner: false,
                is_no_activate: false,
                is_bare_popup: false,
                is_topmost: false,
            },
        ];
        let mut catalog = build_open_window_spotlight_items(&windows, 9999, Language::EnUs);
        catalog.push(SpotlightItem {
            kind: SpotlightItemKind::App,
            title: "Visual Studio Code".into(),
            subtitle: "Applications".into(),
            target: "code.exe".into(),
        });

        // Empty query keeps default app list uncluttered by open windows.
        let empty = build_spotlight_results("", &catalog, &cal, &runtime, now, 0, Language::EnUs, true, true, 7);
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[0].kind, SpotlightItemKind::App);

        // Searching by window title focuses the exact open window.
        let found = build_spotlight_results("spotlight.rs", &catalog, &cal, &runtime, now, 0, Language::EnUs, true, true, 7);
        assert_eq!(found[0].kind, SpotlightItemKind::OpenWindow);
        assert_eq!(found[0].action, SpotlightAction::FocusWindow(WindowId(77)));

        // Minimized window matches by channel/app title and includes minimized tag in subtitle.
        let disc = build_spotlight_results("#general", &catalog, &cal, &runtime, now, 0, Language::EnUs, true, true, 7);
        assert_eq!(disc[0].action, SpotlightAction::FocusWindow(WindowId(88)));
        assert!(disc[0].subtitle.contains("Minimized"));

        // Unit conversion claims the top slot with CopyText action.
        let temp = build_spotlight_results("30 c to f", &catalog, &cal, &runtime, now, 0, Language::EnUs, true, true, 7);
        assert_eq!(temp[0].kind, SpotlightItemKind::Converter);
        assert_eq!(temp[0].title, "= 86 °F");
        assert_eq!(temp[0].action, SpotlightAction::CopyText("86 °F".into()));

        // Currency conversion uses ≈ prefix and localized category in PT-BR.
        let fx = build_spotlight_results("100 usd para brl", &catalog, &cal, &runtime, now, 0, Language::PtBr, true, true, 7);
        assert_eq!(fx[0].kind, SpotlightItemKind::Converter);
        assert!(fx[0].title.starts_with("≈ R$ "));
        assert!(fx[0].subtitle.contains("Moeda (aprox.)"));
    }

    #[test]
    fn spotlight_surfaces_clipboard_history_on_prefix_and_fuzzy_search() {
        let cal = CalendarData::default();
        let runtime = Runtime::default();
        let now = now();
        let mut hist = crate::ClipboardHistory::new();
        hist.push("https://mako.shell/docs");
        hist.push("cargo clippy --workspace --all-targets");

        let mut catalog = hist.build_spotlight_items(Language::EnUs);
        catalog.push(SpotlightItem {
            kind: SpotlightItemKind::App,
            title: "Terminal".into(),
            subtitle: "Applications".into(),
            target: "wt.exe".into(),
        });

        // Empty query excludes clipboard entries.
        let empty = build_spotlight_results("", &catalog, &cal, &runtime, now, 0, Language::EnUs, true, true, 7);
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[0].kind, SpotlightItemKind::App);

        // `clip` lists clipboard history in MRU order followed by Clear Clipboard History action.
        let browse = build_spotlight_results("clip", &catalog, &cal, &runtime, now, 0, Language::EnUs, true, true, 7);
        assert_eq!(browse.len(), 3);
        assert_eq!(browse[0].kind, SpotlightItemKind::Clipboard);
        assert_eq!(
            browse[0].action,
            SpotlightAction::CopyText("cargo clippy --workspace --all-targets".into())
        );
        assert_eq!(
            browse[1].action,
            SpotlightAction::CopyText("https://mako.shell/docs".into())
        );
        assert_eq!(browse[2].action, SpotlightAction::ClearClipboardHistory);

        // `clip docs` filters strictly within clipboard history.
        let filtered = build_spotlight_results("clip docs", &catalog, &cal, &runtime, now, 0, Language::EnUs, true, true, 7);
        assert_eq!(filtered.len(), 1);
        assert_eq!(
            filtered[0].action,
            SpotlightAction::CopyText("https://mako.shell/docs".into())
        );

        // Direct fuzzy search also finds copied snippets.
        let fuzzy = build_spotlight_results("mako.shell", &catalog, &cal, &runtime, now, 0, Language::EnUs, true, true, 7);
        assert_eq!(fuzzy[0].kind, SpotlightItemKind::Clipboard);
        assert_eq!(
            fuzzy[0].action,
            SpotlightAction::CopyText("https://mako.shell/docs".into())
        );
    }

    #[test]
    fn open_window_ranks_above_launching_new_app_and_calendar_is_not_duplicated() {
        let cal = CalendarData::default();
        let runtime = Runtime::default();
        let now = now();
        let windows = vec![WindowInfo {
            id: WindowId(42),
            app_id: "spotify".into(),
            exe_path: r"C:\Apps\Spotify\Spotify.exe".into(),
            title: "Bohemian Rhapsody - Queen".into(),
            class_name: "Chrome_WidgetWin_1".into(),
            pid: 2001,
            is_visible: true,
            is_minimized: false,
            is_focused: false,
            is_tool_window: false,
            is_app_window: false,
            is_cloaked: false,
            has_owner: false,
            is_no_activate: false,
            is_bare_popup: false,
            is_topmost: false,
        }];
        let mut catalog = build_open_window_spotlight_items(&windows, 9999, Language::PtBr);
        catalog.push(SpotlightItem {
            kind: SpotlightItemKind::App,
            title: "Spotify".into(),
            subtitle: "Aplicativos".into(),
            target: "spotify.exe".into(),
        });
        catalog.push(SpotlightItem {
            kind: SpotlightItemKind::App,
            title: "Calendário".into(),
            subtitle: "Aplicativos".into(),
            target: "mako-calendar.exe".into(),
        });

        // Typing "spotify" must prioritize the already-open Spotify window over launching a new app.
        let res = build_spotlight_results("spotify", &catalog, &cal, &runtime, now, 0, Language::PtBr, true, true, 7);
        assert_eq!(res[0].kind, SpotlightItemKind::OpenWindow);
        assert_eq!(res[0].action, SpotlightAction::FocusWindow(WindowId(42)));
        assert!(res.iter().skip(1).any(|e| e.kind == SpotlightItemKind::App && e.title == "Spotify"));

        // Even when the app's exact title ("Chrome") beats the open window's substring ("Google Chrome"),
        // the already-open window still ranks #1.
        let mut chrome_catalog = build_open_window_spotlight_items(
            &[WindowInfo {
                id: WindowId(99),
                app_id: "chrome".into(),
                exe_path: r"C:\Program Files\Google\Chrome\Application\chrome.exe".into(),
                title: "Pull Requests — GitHub".into(),
                class_name: "Chrome_WidgetWin_1".into(),
                pid: 3001,
                is_visible: true,
                is_minimized: false,
                is_focused: false,
                is_tool_window: false,
                is_app_window: false,
                is_cloaked: false,
                has_owner: false,
                is_no_activate: false,
                is_bare_popup: false,
                is_topmost: false,
            }],
            9999,
            Language::PtBr,
        );
        chrome_catalog.push(SpotlightItem {
            kind: SpotlightItemKind::App,
            title: "Chrome".into(),
            subtitle: "Aplicativos".into(),
            target: "chrome.exe".into(),
        });
        let chrome_res = build_spotlight_results("chrome", &chrome_catalog, &cal, &runtime, now, 0, Language::PtBr, true, true, 7);
        assert_eq!(chrome_res[0].kind, SpotlightItemKind::OpenWindow);
        assert_eq!(chrome_res[0].action, SpotlightAction::FocusWindow(WindowId(99)));

        // Typing "calendario" (without accent) matches "Calendário" and shows it only once.
        let cal_res = build_spotlight_results("calendario", &catalog, &cal, &runtime, now, 0, Language::PtBr, true, true, 7);
        let cal_open_count = cal_res
            .iter()
            .filter(|e| e.action == SpotlightAction::OpenCalendarSection(Section::Calendar))
            .count();
        assert_eq!(cal_open_count, 1, "Calendar must not be duplicated: {cal_res:?}");

        // Activity Monitor matches EN and PT-BR queries and deduplicates with catalog entry.
        let act_catalog = vec![SpotlightItem {
            kind: SpotlightItemKind::App,
            title: "Monitor de Atividade".into(),
            subtitle: "Aplicativos".into(),
            target: r"C:\Mako\mako-activity.exe".into(),
        }];
        let act_res = build_spotlight_results("monitor de atividade", &act_catalog, &cal, &runtime, now, 0, Language::PtBr, true, true, 7);
        let act_count = act_res
            .iter()
            .filter(|e| e.action == SpotlightAction::OpenActivityMonitor)
            .count();
        assert_eq!(act_count, 1, "Activity Monitor must not be duplicated: {act_res:?}");

        // Mako Media catalog entry resolves cleanly to OpenMediaPlayer.
        let media_catalog = vec![SpotlightItem {
            kind: SpotlightItemKind::App,
            title: "Mako Media".into(),
            subtitle: "Apps".into(),
            target: r"C:\Mako\mako-media.exe".into(),
        }];
        let media_res = build_spotlight_results("mako media", &media_catalog, &cal, &runtime, now, 0, Language::EnUs, true, true, 7);
        assert!(
            media_res.iter().any(|e| e.action == SpotlightAction::OpenMediaPlayer),
            "Mako Media catalog entry should resolve to OpenMediaPlayer: {media_res:?}"
        );
    }
}
