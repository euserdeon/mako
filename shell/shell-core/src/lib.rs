#![forbid(unsafe_code)]
//! Pure platform-agnostic domain logic for the Mako shell.
//!
//! Zero OS, zero windowing, and zero GPU dependencies (enforced by CI tree gate).

pub mod app_menus;
pub mod defaults;
pub mod desktop;
pub mod display;
pub mod dock;
pub mod dock_visibility;
pub mod emoji;
pub mod emoji_cluster;
pub mod error;
pub mod hud;
pub mod island;
pub mod i18n;
pub mod installed_apps;
pub mod launcher;
pub mod lyrics;
pub mod menu_bar;
pub mod mission_control;
pub mod policy;
pub mod site_app;
pub mod spaces;
pub mod spotlight;
pub mod started_app;
pub mod stack;
pub mod switcher;
pub mod theme;
pub mod tiling;
pub mod tray_filter;
pub mod window;
pub mod window_buttons;
pub mod window_rules;

pub mod activity;
pub mod appearance;
pub mod calendar;
pub mod clipboard;
pub mod clips;
pub mod converter;
pub mod custom_icons;
pub mod icns;
pub mod sonari;

pub use appearance::{
    AccentColor, Appearance, DockEdge, DockEdgeLight, DockPreferences, GlassMode, GlassParameter, GlassPreset, GlassProfile,
    InterfaceTheme, SettingsPage, WallpaperFit, WindowAnimationSettings,
};
pub use calendar::{
    DEFAULT_MENUBAR_EVENT_LOOKAHEAD_MINUTES, MenuBarLiveKind, MenuBarLivePill,
    compute_menu_bar_live_pill,
};
pub use clipboard::{
    ClipboardEntry, ClipboardHistory, MAX_CLIPBOARD_ENTRY_BYTES, MAX_CLIPBOARD_HISTORY,
};
pub use clips::{
    Added, CLIP_HEAD_BYTES, Clip, ClipApp, ClipContents, ClipKeep, ClipKind, ClipSection, ClipShelf,
    ClipboardPreferences, MAX_CLIPS, MAX_PINNED_CLIPS, arrange_clips, clip_kind_name, clip_title,
    clip_when, file_name_of, head_of_files, head_of_text, kind_of_text,
};
pub use converter::{
    ConversionResult, CurrencyRateLookup, UnitCategory, UnitSpec, convert_by_index,
    evaluate_conversion,
};
pub use custom_icons::{CustomIcon, CustomIconStore};
pub use defaults::DefaultsPreferences;
pub use desktop::{DesktopPreferences, DesktopSort, DesktopStackBy};
pub use display::{DockAppsScope, DockDisplays, DockPosition, dock_anchor, dock_anchor_for};
pub use dock::{
    DockCommand, DockConfig, DockItem, DockModel, DockUtilityItem, DockUtilityKind,
    MAX_DOCK_MENU_WINDOWS, MAX_RECENT_DOCK_APPS, MINIMIZED_PICTURE_SIDE, PinnedApp,
    TRASH_UTILITY_ID, format_dock_window_label, minimized_utility_id,
};
pub use dock_visibility::{DockHideMode, DockSlide, DockVisibility, VisibilityInput};
pub use emoji::{
    Emoji, EmojiGroup, EmojiHabits, EmojiNames, RECENT_EMOJIS, SkinTone, emoji_at, emoji_names, emoji_symbols, emojis,
    find_emojis,
};
pub use emoji_cluster::{
    TextCluster, TextClusters, contains_emoji_cluster, next_cluster_char_offset,
    prev_cluster_char_offset, snap_char_offset_to_cluster, text_clusters,
};
pub use error::CoreError;
pub use hud::{
    BRIGHTNESS_STEP_PERCENT, HUD_HOLD_SECONDS, HudPhase, MEDIA_HUD_HOLD_SECONDS,
    MediaTrackTracker, SystemHudEvent, SystemHudKind, SystemHudState, VOLUME_STEP_PERCENT,
    step_brightness_percent, step_volume_percent,
};
pub use island::{ISLAND_BESIDE_WORDS, ISLAND_LYRICS, ISLAND_TAB_PITCH, ISLAND_TRAVEL, 
    Island, IslandDisplay, IslandGeometry, IslandIdle, IslandLists, IslandLook, IslandModule, IslandMusic, IslandNews,
    IslandOpening, IslandPart, IslandPreferences, IslandShape, IslandSlide, IslandTab, IslandView,
};
pub use i18n::{
    ActivityStrings, CalculatorStrings, Language, LanguagePreference, MediaStrings, NotesStrings,
    SonariStrings, UiStrings, active_language, activity_strings, activity_strings_in,
    calculator_strings, calculator_strings_in, media_strings, media_strings_in, notes_strings,
    notes_strings_in, set_active_language, sonari_strings_in, ui_strings,
};
pub use launcher::{
    AppKind, LAUNCHER_PLACES, LauncherCard, LauncherPreferences, LauncherSize, LauncherStyle,
    LauncherTab,
};
pub use lyrics::{LyricLine, Lyrics, Song};
pub use menu_bar::{
    ActiveAppInfo, ActiveAppWindow, AudioDevice, BatteryDisplayMode, BatteryStatus,
    BluetoothDevice, BluetoothKind, CalendarCell,
    CalendarMonth, ControlCenterState, MAX_PINNED_TRAY_BAR_ICONS, MediaPlaybackState,
    MenuBarBackground, MenuBarConfig, MenuBarEventMode, MenuBarHideMode, MenuBarLook, MenuBarShape, MenuBarStyle,
    MenuBarTone, NearbySharing, NetworkKind, NetworkStatus, NowPlayingPill, PowerMode,
    SpotlightHotkey, SpotlightItem, SpotlightItemKind, TopBarItemId, TopBarMenuKind,
    TopBarSystemItem,
    TrayDisplayMode, TrayIconEntry, WifiNetwork, evaluate_calculator_expr, fold_latin_lower,
    format_calendar_heading, format_menu_bar_clock, format_now_playing_pill, format_remaining_time,
    fuzzy_score,
    is_builtin_windows_tray_exe, is_builtin_windows_tray_item, normalize_tray_pin_key,
    sanitize_tray_tooltip, select_pinned_tray_items,
};
pub use mission_control::{
    ArrowKey, CornerWatch, DesktopPeek, ExposeArea, ExposeCandidate, ExposeMotion, ExposePhase,
    ExposeRect, ExposeScope, ExposeWindow, HotCornerAction, HotCornerWatch, HotCorners,
    MissionControlKeys, MissionControlPreferences, PeekStep, ScreenCorner, choose_expose_windows,
    corner_at, hit_expose, layout_expose, layout_minimized_row, reading_order, step_selection,
    tab_selection,
};
pub use policy::should_show_in_dock;
pub use site_app::{
    SiteAppState, is_site_app, is_users_site_app, set_site_app_names, site_app_args, site_app_args_at, site_app_key,
    site_app_name,
};
pub use spaces::{
    SpaceId, SpaceStep, Spaces, StripHit, StripLayout, StripMotion, add_steps, hit_strip, layout_strip,
    remove_button, remove_steps, space_key_name, steps_to, strip_band_holds,
};
pub use started_app::StartedApp;
pub use spotlight::{
    SpotlightAction, SpotlightCommand, SpotlightEntry, build_open_window_spotlight_items,
    build_spotlight_results, format_event_when, format_wall_time, parse_colon_duration_prefix,
    parse_duration_prefix, parse_spotlight_command, parse_time_prefix,
};
pub use stack::{
    EffectiveStackView, PinnedStack, StackDisplayAs, StackEntry, StackHistoryEntry, StackNavState,
    StackSortBy, StackViewMode, folder_display_name, format_stack_file_size, normalize_folder_path,
    sort_stack_entries, stack_id_for_path,
};
pub use switcher::{
    AppOnItsWay, MruWindowOrder, SwitcherAppEntry, SwitcherPhase, WindowSwitcherState,
};
pub use theme::{DockTheme, DockThemeMode};
pub use tiling::{TileAction, TileHistory, compute_cross_monitor_rect, compute_tile_rect};
pub use window_buttons::{AppExe, AppsLeftOut, WindowButtonsPreferences};
pub use window_rules::{
    NewWindowFacts, NewWindowSize, NewWindowVerdict, OneAppWatch, OpenWindow, WindowPreferences,
    new_window_rect, new_window_verdict, windows_to_put_away,
};
pub use window::{
    IconBitmap, MonitorMetrics, MovedPixels, ScreenRect, WindowId, WindowInfo, app_windows_all_minimized,
    app_windows_focused, display_name_from_exe, normalize_app_id, order_app_window_ids,
    primary_app_window,
};
