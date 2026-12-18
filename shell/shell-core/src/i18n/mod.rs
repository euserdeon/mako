//! Everything Mako says, in every language it speaks.
//!
//! Each language is one file beside this one ([`en_us`], [`pt_br`]) holding the same catalogs;
//! a text missing from one of them does not compile. To add a language: copy `en_us.rs`,
//! translate it, add its [`Language`] (and [`LanguagePreference`]), and follow the compiler to
//! the few places that form dates and numbers by language.
//!
//! No text a user reads is written anywhere else: code takes it from [`ui_strings`],
//! [`calendar_strings`], [`settings_strings`] or [`finder_strings`]. Texts with something to
//! fill in hold `{0}`, `{1}`… in the order the language wants them; [`fill`] puts it there.
//!
//! [`calendar_strings`]: crate::calendar::strings::calendar_strings

use std::cell::Cell;
use std::fmt::Display;
use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

pub mod en_us;
pub mod pt_br;

/// A language Mako speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    PtBr,
    #[default]
    EnUs,
}

impl Language {
    pub const ALL: [Self; 2] = [Self::EnUs, Self::PtBr];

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

    /// The language's name in itself, as a list of languages shows it.
    pub const fn native_name(self) -> &'static str {
        match self {
            Self::PtBr => "Portugu\u{ea}s",
            Self::EnUs => "English",
        }
    }
}

/// User preference for UI language persisted in `dock.json`: English unless another is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LanguagePreference {
    /// The language Windows is in.
    Auto,
    PtBr,
    #[default]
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

impl From<Language> for LanguagePreference {
    fn from(lang: Language) -> Self {
        match lang {
            Language::PtBr => Self::PtBr,
            Language::EnUs => Self::EnUs,
        }
    }
}

/// The language this process speaks, for the apps whose texts are made far from any setting
/// (Finder's file kinds, its workers' errors). An app sets it as it starts and when the
/// preference changes.
static ACTIVE: AtomicU8 = AtomicU8::new(Language::EnUs as u8);

thread_local! {
    static SCOPED: Cell<Option<Language>> = const { Cell::new(None) };
}

/// Makes `lang` the language of this process. Returns whether it changed.
pub fn set_active_language(lang: Language) -> bool {
    ACTIVE.swap(lang as u8, Ordering::Relaxed) != lang as u8
}

/// The language this process speaks.
pub fn active_language() -> Language {
    SCOPED.get().unwrap_or_else(|| {
        let active = ACTIVE.load(Ordering::Relaxed);
        Language::ALL
            .into_iter()
            .find(|lang| *lang as u8 == active)
            .unwrap_or_default()
    })
}

/// Runs `act` with this thread speaking `lang`, whatever the process speaks.
pub fn with_language<T>(lang: Language, act: impl FnOnce() -> T) -> T {
    struct Restore(Option<Language>);
    impl Drop for Restore {
        fn drop(&mut self) {
            SCOPED.set(self.0);
        }
    }
    let _restore = Restore(SCOPED.replace(Some(lang)));
    act()
}

/// `text` with `{0}`, `{1}`… replaced by `args`.
pub fn fill(text: &str, args: &[&dyn Display]) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let inside = &rest[open + 1..];
        let arg = inside.find('}').and_then(|close| {
            let arg = args.get(inside[..close].parse::<usize>().ok()?)?;
            Some((arg, close))
        });
        rest = match arg {
            Some((arg, close)) => {
                out.push_str(&arg.to_string());
                &inside[close + 1..]
            }
            None => {
                out.push('{');
                inside
            }
        };
    }
    out.push_str(rest);
    out
}

/// Declares a catalog of texts and, for the tests, the list of them all.
macro_rules! catalog {
    ($(#[$doc:meta])* pub struct $name:ident { $($field:ident,)* }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy)]
        pub struct $name {
            $(pub $field: &'static str,)*
        }

        impl $name {
            /// Every text, with its name.
            pub fn entries(&self) -> Vec<(&'static str, &'static str)> {
                vec![$((stringify!($field), self.$field),)*]
            }
        }
    };
}

catalog! {
    /// What Settings says.
    pub struct SettingsStrings {
        appearance,
        desktop_dock,
        menu_bar,
        wifi,
        bluetooth,
        network,
        vpn,
        battery,
        general,
        accessibility,
        displays,
        spotlight,
        wallpaper,
        notifications,
        sound,
        search,
        search_no_results,
        unavailable,
        // General pane.
        language_region,
        language,
        language_hint,
        language_system,
        general_startup,
        general_autostart,
        general_autostart_hint,
        general_replace_taskbar,
        general_replace_taskbar_hint,
        general_run_as_admin,
        general_run_as_admin_hint,
        general_profile,
        general_profile_row,
        general_profile_hint,
        general_export,
        general_import,
        general_recovery,
        general_recovery_hint,
        general_recovery_ready,
        general_recovery_missing,
        // Sliders: their names, the ends of their tracks and their values.
        size,
        magnification,
        edge_gap,
        near,
        far,
        reveal_delay,
        tint,
        blur,
        saturation,
        refraction,
        bevel,
        dispersion,
        rim,
        shadow,
        low_tint,
        high_tint,
        low_blur,
        high_blur,
        low_saturation,
        high_saturation,
        low_refraction,
        high_refraction,
        low_bevel,
        high_bevel,
        low_dispersion,
        high_dispersion,
        low_rim,
        high_rim,
        low_shadow,
        high_shadow,
        small,
        large,
        off,
        instant,
        // Appearance pane.
        liquid_glass,
        theme,
        color,
        tint_color,
        glass_options,
        presets,
        material,
        material_live,
        material_preview,
        hero_caption,
        reset,
        light,
        dark,
        auto,
        match_system,
        light_glass,
        dark_glass,
        dynamic_light,
        dynamic_dark,
        multicolor,
        blue,
        purple,
        pink,
        red,
        orange,
        yellow,
        green,
        graphite,
        preset_tahoe,
        preset_crystal,
        preset_frosted,
        preset_wet_ice,
        // Desktop & Dock pane.
        dock,
        position,
        left,
        bottom,
        right,
        minimize_using,
        genie_effect,
        scale_effect,
        double_click_title,
        zoom,
        minimize,
        minimize_into_icon,
        hide_dock,
        never,
        always,
        when_covered,
        show_dock_on,
        show_apps_from,
        main_display,
        all_displays,
        this_display,
        animate_opening,
        show_indicators,
        show_recents,
        app_icons,
        windows,
        window_animations,
        window_animations_hint,
        top_scale,
        top_scale_hint,
        system_overlays,
        system_hud,
        system_hud_hint,
        media_hud,
        media_hud_hint,
        window_switcher,
        window_switcher_hint,
        launcher_key,
        launcher_key_hint,
        launcher_icon,
        launcher_icon_hint,
        // Launcher pane.
        launcher,
        launcher_look,
        launcher_size,
        launcher_size_compact,
        launcher_size_standard,
        launcher_size_large,
        launcher_blur_dynamic,
        launcher_blur_dynamic_hint,
        launcher_blur_auto,
        launcher_blur,
        launcher_blur_around,
        launcher_blur_around_hint,
        launcher_show_power,
        launcher_tabs,
        launcher_tab_first,
        launcher_tab_second,
        launcher_tab_third,
        launcher_tab_fourth,
        launcher_tab_fifth,
        launcher_tab_none,
        launcher_tab_home,
        launcher_tab_apps,
        launcher_tab_files,
        launcher_tab_actions,
        launcher_tab_clipboard,
        // The same, short enough to go under its icon.
        launcher_tab_clipboard_short,
        launcher_home_section,
        launcher_show_most_used,
        launcher_show_recent_files,
        launcher_column,
        launcher_show_column,
        launcher_show_column_hint,
        launcher_card_first,
        launcher_card_second,
        launcher_card_third,
        launcher_card_fourth,
        launcher_card_fifth,
        launcher_card_none,
        launcher_card_clock,
        launcher_card_music,
        launcher_card_controls,
        launcher_card_upcoming,
        launcher_card_levels,
        launcher_reset_row,
        launcher_reset_hint,
        window_tiling,
        window_tiling_hint,
        window_buttons,
        window_buttons_left,
        window_buttons_left_hint,
        window_buttons_apps,
        window_buttons_apps_all,
        window_buttons_apps_one_off,
        window_buttons_apps_off,
        window_buttons_apps_listed,
        window_buttons_apps_hint,
        beta,
        // Menu Bar pane.
        show_menu_bar,
        show_menu_bar_hint,
        hide_menu_bar,
        in_full_screen,
        show_menu_bar_on,
        menu_bar_controls,
        menu_bar_look,
        menu_bar_reveal_delay,
        menu_bar_style,
        menu_bar_clear,
        menu_bar_frosted,
        menu_bar_shape,
        menu_bar_attached,
        menu_bar_floating,
        menu_bar_background,
        menu_bar_with_window,
        menu_bar_opacity,
        menu_bar_low_opacity,
        menu_bar_high_opacity,
        menu_bar_tint,
        menu_bar_as_dock,
        menu_bar_tone,
        menu_bar_as_mako,
        show_battery,
        automatic,
        show_battery_percentage,
        system_tray,
        clock,
        clock_12,
        clock_24,
        show_live_timer,
        show_live_timer_hint,
        show_next_event,
        event_within_2h,
        event_within_15m,
        show_now_playing,
        show_now_playing_hint,
        open_spotlight,
        open_spotlight_hint,
        spotlight_quick_actions,
        spotlight_quick_actions_hint,
        spotlight_clipboard_history,
        spotlight_clipboard_history_hint,
        // Spotlight pane.
        spotlight_shortcut_section,
        spotlight_shortcut_key,
        shortcut_alt_space,
        shortcut_ctrl_space,
        shortcut_ctrl_alt_space,
        shortcut_alt_s,
        spotlight_categories,
        spotlight_open_windows,
        spotlight_open_windows_hint,
        // Wallpaper pane.
        wallpaper_desktop,
        wallpaper_picture,
        wallpaper_choose,
        wallpaper_fit,
        wallpaper_fit_fill,
        wallpaper_fit_fit,
        wallpaper_fit_stretch,
        wallpaper_fit_center,
        wallpaper_fit_span,
        wallpaper_dynamic_section,
        wallpaper_dynamic,
        wallpaper_dynamic_hint,
        wallpaper_light_row,
        wallpaper_dark_row,
        wallpaper_not_set,
        // Sidebar user profile card.
        local_account,
        // Desktop pane.
        desktop,
        island,
        island_show,
        island_show_hint,
        island_idle,
        island_idle_hidden,
        island_idle_small,
        island_idle_clock,
        island_idle_system,
        island_hide,
        island_opening,
        island_opening_click,
        island_opening_hover,
        island_display,
        island_display_main,
        island_display_pointer,
        island_look,
        island_material,
        island_black,
        island_shape,
        island_notch,
        island_pill,
        island_corners,
        island_square,
        island_round,
        island_bounce,
        island_firm,
        island_bouncy,
        island_cover_color,
        island_cover_color_hint,
        island_shows,
        island_music,
        island_music_hint,
        island_lyrics,
        island_lyrics_about,
        island_lyrics_small,
        island_lyrics_small_hint,
        island_lyrics_timing,
        island_lyrics_later,
        island_lyrics_sooner,
        island_notices,
        island_notices_hint,
        island_levels,
        island_levels_hint,
        island_timers,
        island_timers_hint,
        island_clipboard,
        island_clipboard_hint,
        island_files,
        island_files_hint,
        island_system,
        island_system_hint,
        island_more,
        island_over_full_screen,
        island_over_full_screen_hint,
        island_allow,
        island_allow_hint,
        island_allow_button,
        desktop_draw,
        desktop_draw_hint,
        desktop_stacks,
        desktop_view,
        desktop_icon_size,
        desktop_grid,
        desktop_grid_tight,
        desktop_grid_wide,
        desktop_text_size,
        desktop_label,
        desktop_label_bottom,
        desktop_label_right,
        desktop_info,
        desktop_info_hint,
        desktop_preview,
        desktop_preview_hint,
        desktop_shown,
        desktop_hard_disks,
        desktop_external_disks,
        desktop_optical_disks,
        desktop_servers,
        desktop_reveal,
        desktop_reveal_hint,
        // Default Apps pane.
        defaults,
        defaults_file_manager,
        defaults_finder_win_e,
        defaults_finder_win_e_hint,
        defaults_finder_mako_folders,
        defaults_finder_mako_folders_hint,
        defaults_finder_system,
        defaults_finder_system_hint,
        defaults_activity_section,
        defaults_activity_shortcut,
        defaults_activity_shortcut_hint,
        defaults_activity_system,
        defaults_activity_system_hint,
        defaults_shell_section,
        defaults_reset_section,
        defaults_restore_windows,
        defaults_restore_windows_hint,
        defaults_restore_button,
        defaults_binary_missing,
    }
}

catalog! {
    /// What Finder says.
    pub struct FinderStrings {
        // Kinds of file.
        folder,
        volume,
        pdf_document,
        alias,
        application,
        image,
        image_of,
        icon_image,
        audio,
        audio_of,
        video,
        video_of,
        movie_of,
        source_code,
        source_of,
        script_of,
        stylesheet,
        archive,
        archive_of,
        compressed_archive,
        disk_image,
        document,
        document_of,
        spreadsheet,
        presentation,
        plain_text,
        log_file,
        file_of,
        removable_volume,
        network_volume,
        local_volume,
        // Places and the sidebar.
        recents,
        applications,
        this_pc,
        search_title,
        drive_title,
        favorites,
        locations,
        tags,
        desktop,
        documents,
        downloads,
        pictures,
        music,
        videos,
        home,
        removable_disk,
        network_drive,
        optical_drive,
        local_disk,
        red,
        orange,
        yellow,
        green,
        blue,
        purple,
        gray,
        // Dates and the status bar.
        today_at,
        yesterday_at,
        date_at,
        one_item,
        items,
        selected,
        available,
        // The window.
        search,
        name,
        size,
        kind,
        date_modified,
        modified,
        created,
        modified_on,
        no_matches,
        empty_folder,
        loading,
        loading_place,
        opening_place,
        connecting_to,
        keep_browsing,
        cancel,
        connection_canceled,
        location_unavailable,
        unable_to_connect,
        try_again,
        open_app,
        loading_preview,
        preview_truncated,
        drag_more,
        drag_copy,
        window_title,
        untitled_folder,
        // What went wrong.
        unreachable,
        access_denied,
        not_found,
        could_not_open,
        create_folder_failed,
        rename_failed,
        copy_failed,
        move_failed,
        trash_failed,
        delete_failed,
        // Menus.
        new_tab,
        new_folder,
        folders_on_top,
        show_hidden,
        show_path_bar,
        go_to_folder,
        go_to_folder_placeholder,
        go_to_folder_not_found,
        go_to_folder_hint,
        go_btn,
        open_in_new_tab,
        copy_path,
        path_copied,
        open_in_terminal,
        reveal_in_explorer,
        open,
        quick_look,
        cut,
        copy,
        paste,
        rename,
        get_info,
        move_to_trash,
        delete_permanently,
        // Undo/Redo, Duplicate & Batch Rename.
        undo,
        redo,
        undo_rename,
        undo_move,
        undo_create_folder,
        undo_duplicate,
        redo_rename,
        redo_move,
        redo_create_folder,
        redo_duplicate,
        undid_action,
        redid_action,
        nothing_to_undo,
        nothing_to_redo,
        duplicate,
        duplicate_suffix,
        duplicate_failed,
        batch_rename_title,
        batch_rename_menu,
        batch_mode_replace,
        batch_mode_add,
        batch_mode_format,
        batch_find,
        batch_replace_with,
        batch_add_text,
        batch_before_name,
        batch_after_name,
        batch_custom_format,
        batch_start_at,
        batch_example,
        batch_conflict,
        batch_invalid_name,
        batch_no_changes,
        batch_renamed_count,
        rename_btn,
        // Preview Inspector, Quick Look Pro & Pinned Favorites.
        show_preview,
        preview_no_selection,
        preview_selected_count,
        preview_total_size,
        preview_where,
        preview_dimensions,
        preview_tags_label,
        quicklook_page_of,
        add_to_sidebar,
        remove_from_sidebar,
        pinned_to_sidebar,
        removed_from_sidebar,
        inspector_open,
        inspector_quick_look,
        inspector_copy_path,
        inspector_terminal,
        inspector_reveal,
    }
}

catalog! {
    /// What the desktop says: its menus, its stacks and what goes wrong there. The names are
    /// those of the macOS Finder.
    pub struct DesktopStrings {
        new_folder,
        new_folder_with,
        new_folder_with_items,
        untitled_folder,
        paste_item,
        paste_items,
        get_info,
        change_wallpaper,
        use_stacks,
        group_stacks_by,
        sort_by,
        clean_up,
        clean_up_by,
        clean_up_selection,
        view_options,
        sort_none,
        snap_to_grid,
        by_name,
        by_kind,
        by_last_opened,
        by_added,
        by_modified,
        by_created,
        by_size,
        by_tags,
        open_with,
        usual_program,
        other_program,
        open_with_program,
        move_to_trash,
        compress_one,
        compress,
        archive_name,
        make_alias,
        alias_name,
        tags,
        eject,
        eject_one,
        more_options,
        stack_applications,
        stack_screenshots,
        stack_images,
        stack_movies,
        stack_music,
        stack_pdf,
        stack_documents,
        stack_spreadsheets,
        stack_presentations,
        stack_source_code,
        stack_other,
        today,
        yesterday,
        previous_days,
        no_tags,
        one_item,
        items,
        picture_size,
        disk_free,
        name_taken,
        folder_in_use,
        could_not,
        could_not_eject,
    }
}

catalog! {
    /// Localized copy for Mako Activity Monitor.
    pub struct ActivityStrings {
        app_title,
        tab_cpu,
        tab_memory,
        tab_energy,
        tab_disk,
        tab_network,
        not_available_yet,
        filter_all,
        filter_hierarchical,
        filter_my_processes,
        filter_windowed,
        refresh_fast,
        refresh_normal,
        refresh_slow,
        kind_x64,
        kind_x86,
        kind_arm64,
        kind_system,
        kind_unknown,
        col_process_name,
        col_cpu_percent,
        col_cpu_time,
        col_threads,
        col_wake_ups,
        col_kind,
        col_pid,
        col_user,
        col_handles,
        col_memory,
        col_commit,
        col_shared,
        col_gpu_percent,
        col_gpu_time,
        col_energy_impact,
        col_avg_energy,
        col_power_mode,
        col_bytes_written,
        col_bytes_read,
        col_write_rate,
        col_read_rate,
        col_io_ops,
        col_sent_bytes,
        col_rcvd_bytes,
        col_sent_rate,
        col_rcvd_rate,
        col_connections,
        power_eco,
        power_normal,
        power_ac,
        power_battery,
        power_charging,
        power_desktop,
        search_placeholder,
        no_matching_processes,
        loading_processes,
        footer_system,
        footer_user,
        footer_idle,
        footer_cpu_load,
        footer_threads,
        footer_processes,
        footer_physical_memory,
        footer_memory_used,
        footer_cached_files,
        footer_swap_used,
        footer_memory_pressure,
        footer_app_memory,
        footer_wired_memory,
        footer_commit,
        footer_energy_impact,
        footer_energy_graph,
        footer_battery,
        footer_power_source,
        footer_time_remaining,
        footer_reads_in,
        footer_writes_out,
        footer_data_read,
        footer_data_written,
        footer_disk_activity,
        footer_reads_per_sec,
        footer_writes_per_sec,
        footer_read_rate,
        footer_write_rate,
        footer_packets_in,
        footer_packets_out,
        footer_data_received,
        footer_data_sent,
        footer_network_graph,
        footer_packets_in_sec,
        footer_packets_out_sec,
        footer_recv_rate,
        footer_sent_rate,
        footer_etw_hint,
        menu_inspect,
        menu_quit_process,
        menu_open_location,
        menu_copy_pid,
        menu_copy_path,
        menu_refresh_now,
        menu_view_section,
        menu_refresh_section,
        menu_columns_section,
        menu_reset_columns,
        menu_expand_all,
        menu_collapse_all,
        quit_dialog_title,
        quit_dialog_body,
        quit_dialog_protected,
        btn_cancel,
        btn_quit,
        btn_force_quit,
        btn_close,
        status_access_denied,
        status_not_found,
        status_no_window,
        status_quit_sent,
        status_force_quit_done,
        status_copied,
        inspect_title,
        inspect_pid,
        inspect_parent,
        inspect_user,
        inspect_kind,
        inspect_priority,
        inspect_session,
        inspect_path,
        inspect_path_unavailable,
        inspect_cpu_section,
        inspect_memory_section,
        inspect_private_mem,
        inspect_peak_mem,
        inspect_commit_mem,
        inspect_shared_mem,
        inspect_disk_read,
        inspect_disk_written,
        inspect_children,
        inspect_no_children,
        inspect_exited,
        system_idle_process,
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

    // Mako menu
    pub about_mako: &'static str,
    pub mako_preferences: &'static str,
    pub appearance: &'static str,
    pub theme_light: &'static str,
    pub theme_dark: &'static str,
    pub theme_dynamic_light: &'static str,
    pub theme_dynamic_dark: &'static str,
    pub force_quit: &'static str,
    pub activity_monitor: &'static str,
    pub sleep: &'static str,
    pub restart: &'static str,
    pub shutdown: &'static str,
    pub lock_screen: &'static str,
    pub quit_mako_restore: &'static str,
    pub key_space: &'static str,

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
    pub ethernet_title: &'static str,
    pub connected_label: &'static str,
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
    pub search_converter: &'static str,
    pub search_currency_approx: &'static str,
    pub search_open_window: &'static str,
    pub search_clipboard_category: &'static str,
    pub search_apps: &'static str,
    pub search_folders: &'static str,
    pub search_recent: &'static str,
    pub search_copy_hint: &'static str,
    pub search_no_results: &'static str,
    pub search_timer_start: &'static str,
    pub search_timer_start_named: &'static str,
    pub search_timer_subtitle: &'static str,
    pub search_timer_running: &'static str,
    pub search_timer_paused: &'static str,
    pub search_timer_pause_hint: &'static str,
    pub search_timer_resume_hint: &'static str,
    pub search_alarm_create: &'static str,
    pub search_alarm_create_named: &'static str,
    pub search_alarm_subtitle: &'static str,
    pub search_event_create: &'static str,
    pub search_event_subtitle: &'static str,
    pub search_event_open_hint: &'static str,
    pub search_action_category: &'static str,
    pub search_settings_category: &'static str,
    pub search_action_light_mode: &'static str,
    pub search_action_dark_mode: &'static str,
    pub search_action_auto_mode: &'static str,
    pub search_action_toggle_dnd: &'static str,
    pub search_action_empty_trash: &'static str,
    pub search_action_clear_clipboard: &'static str,
    pub search_action_lock_screen: &'static str,
    pub search_action_sleep: &'static str,
    pub search_action_open_calendar: &'static str,
    pub search_action_open_timers: &'static str,
    pub search_action_open_alarms: &'static str,
    pub search_action_open_stopwatch: &'static str,
    pub search_action_open_world_clock: &'static str,
    pub search_action_open_activity_monitor: &'static str,
    pub search_footer_hint: &'static str,

    // Menu Bar Live Timer & Agenda Popover
    pub menubar_live_title: &'static str,
    pub menubar_live_quick_timers: &'static str,
    pub menubar_live_active_timers: &'static str,
    pub menubar_live_no_timers: &'static str,
    pub menubar_live_up_next: &'static str,
    pub menubar_live_no_events: &'static str,
    pub menubar_live_open_calendar: &'static str,
    pub menubar_live_open_timers: &'static str,
    pub menubar_live_plus_one_min: &'static str,
    pub menubar_live_now: &'static str,
    pub island_copied: &'static str,
    pub island_cpu: &'static str,
    pub island_memory: &'static str,
    pub island_ram: &'static str,
    pub island_video: &'static str,
    pub island_timer: &'static str,
    pub island_next: &'static str,
    pub island_nothing_next: &'static str,
    pub island_last_copied: &'static str,
    pub island_nothing_copied: &'static str,
    pub island_nothing_plays: &'static str,
    pub island_lyrics_search: &'static str,
    pub island_no_lyrics: &'static str,
    pub island_lyrics_offline: &'static str,
    pub island_output: &'static str,
    pub island_in_tray: &'static str,
    pub island_tray: &'static str,
    pub island_drop_here: &'static str,
    pub island_alarm: &'static str,
    pub island_open: &'static str,
    pub island_dismiss: &'static str,
    pub menubar_live_in_minutes: &'static str,
    pub menubar_live_in_hours_mins: &'static str,
    pub menubar_live_in_hours: &'static str,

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
    pub cc_nearby_title: &'static str,
    pub cc_nearby_detail_title: &'static str,
    pub cc_nearby_my_devices: &'static str,
    pub cc_nearby_everyone: &'static str,
    pub cc_nearby_settings: &'static str,
    pub cc_edit_controls: &'static str,
    pub cc_searching: &'static str,
    pub cc_devices: &'static str,
    pub cc_no_devices: &'static str,
    pub cc_bluetooth_settings: &'static str,
    pub cc_wifi_settings: &'static str,
    pub cc_dark_mode: &'static str,
    pub cc_display_settings: &'static str,
    pub cc_output: &'static str,
    pub cc_focus_settings: &'static str,
    pub cc_not_available_yet: &'static str,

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
    pub shortcuts_title: &'static str,
    pub shortcut_window_switcher: &'static str,
    /// The launcher, as the Dock's menu names it.
    pub launcher: &'static str,
    pub launcher_search: &'static str,
    pub launcher_most_used: &'static str,
    pub launcher_recent_files: &'static str,
    pub launcher_all_apps: &'static str,
    pub launcher_power: &'static str,
    /// The user's own account, and what can be done with it.
    pub launcher_account: &'static str,
    pub launcher_account_settings: &'static str,
    pub sign_out: &'static str,
    pub confirm_sign_out_title: &'static str,
    pub confirm_sign_out_body: &'static str,
    /// While the apps on this PC are still being looked for.
    pub launcher_no_apps: &'static str,
    pub launcher_no_recent_files: &'static str,
    pub launcher_files_more: &'static str,
    pub launcher_kind_all: &'static str,
    pub launcher_kind_create: &'static str,
    pub launcher_kind_games: &'static str,
    pub launcher_kind_chat: &'static str,
    pub launcher_kind_internet: &'static str,
    pub launcher_kind_work: &'static str,
    pub launcher_kind_tools: &'static str,
    pub launcher_files_all: &'static str,
    pub launcher_files_images: &'static str,
    pub launcher_files_documents: &'static str,
    pub launcher_files_folders: &'static str,
    pub launcher_files_none: &'static str,
    pub launcher_actions_hint: &'static str,
    pub launcher_action_timer: &'static str,
    /// Under the timer's number of minutes.
    pub launcher_action_minutes: &'static str,
    pub launcher_action_stopwatch: &'static str,
    pub launcher_action_calendar: &'static str,
    pub launcher_action_capture: &'static str,
    pub launcher_action_look: &'static str,
    pub launcher_action_wallpaper: &'static str,
    pub launcher_action_trash: &'static str,
    pub launcher_trash_empty: &'static str,
    pub launcher_action_dnd: &'static str,
    pub launcher_action_customize: &'static str,
    pub launcher_action_dock: &'static str,
    pub launcher_clipboard_hint: &'static str,
    pub launcher_clipboard_empty: &'static str,
    pub launcher_clipboard_off: &'static str,
    pub launcher_clipboard_clear: &'static str,
    pub shortcut_window_tiling: &'static str,
    pub shortcut_finder_goto: &'static str,
    pub shortcut_finder_bars: &'static str,
    pub shortcut_finder_quicklook: &'static str,
    pub shortcut_finder_ops: &'static str,
    pub welcome_menu: &'static str,
    pub welcome_title: &'static str,
    pub welcome_subtitle: &'static str,
    pub welcome_spotlight_title: &'static str,
    pub welcome_spotlight_desc: &'static str,
    pub welcome_windows_title: &'static str,
    pub welcome_windows_desc: &'static str,
    pub welcome_apps_title: &'static str,
    pub welcome_apps_desc: &'static str,
    pub welcome_recovery_title: &'static str,
    pub welcome_recovery_desc: &'static str,
    pub welcome_open_settings: &'static str,
    pub welcome_get_started: &'static str,
    pub dock_menu_settings: &'static str,
    pub dock_menu_replace_taskbar: &'static str,
    pub dock_menu_autostart: &'static str,
    pub dock_menu_pin: &'static str,
    pub dock_menu_unpin: &'static str,
    pub dock_menu_remove_recent: &'static str,
    pub dock_menu_show: &'static str,
    pub dock_menu_show_all_windows: &'static str,
    pub dock_menu_minimize_all: &'static str,
    pub dock_menu_close: &'static str,
    pub dock_menu_close_all: &'static str,
    pub dock_menu_quit: &'static str,
    pub dock_trash: &'static str,
    pub dock_menu_open: &'static str,
    pub dock_menu_empty_trash: &'static str,
    pub dock_menu_add_folder: &'static str,

    // Dock Stacks (pinned folders)
    pub stack_sort_by: &'static str,
    pub stack_sort_name: &'static str,
    pub stack_sort_date_modified: &'static str,
    pub stack_sort_date_created: &'static str,
    pub stack_sort_kind: &'static str,
    pub stack_display_as: &'static str,
    pub stack_display_folder: &'static str,
    pub stack_display_stack: &'static str,
    pub stack_view_as: &'static str,
    pub stack_view_auto: &'static str,
    pub stack_view_fan: &'static str,
    pub stack_view_grid: &'static str,
    pub stack_view_list: &'static str,
    pub stack_open_in_finder: &'static str,
    pub stack_remove_from_dock: &'static str,
    pub stack_empty: &'static str,
    pub stack_empty_hint: &'static str,
    pub stack_missing: &'static str,
    pub stack_missing_hint: &'static str,
    pub stack_more_in_finder: &'static str,
    pub stack_item_count_one: &'static str,
    pub stack_item_count_many: &'static str,

    // Floating System HUD (Volume / Mute / Brightness)
    pub hud_volume: &'static str,
    pub hud_muted: &'static str,
    pub hud_brightness: &'static str,

    // Liquid Glass Alt+Tab Window Switcher
    pub switcher_minimized: &'static str,

    // System Tray popover & pinned bar menu
    pub tray_title: &'static str,
    pub tray_empty: &'static str,
    pub tray_empty_hint: &'static str,
    pub tray_open_windows: &'static str,
    pub tray_pin_bar: &'static str,
    pub tray_unpin_bar: &'static str,
    pub tray_open_app: &'static str,
    pub tray_native_menu: &'static str,
    pub tray_open_panel: &'static str,
    pub tray_pinned_section: &'static str,
    pub tray_hidden_section: &'static str,
    pub tray_hint: &'static str,

    // Calendar names
    pub weekdays_short: [&'static str; 7],
    pub weekdays_letter: [&'static str; 7],
    pub weekdays_full: [&'static str; 7],
    pub months_short: [&'static str; 12],
    pub months_full: [&'static str; 12],
}

#[inline]
pub const fn ui_strings(lang: Language) -> &'static UiStrings {
    match lang {
        Language::PtBr => &pt_br::SHELL,
        Language::EnUs => &en_us::SHELL,
    }
}

pub const fn settings_strings(lang: Language) -> &'static SettingsStrings {
    match lang {
        Language::PtBr => &pt_br::SETTINGS,
        Language::EnUs => &en_us::SETTINGS,
    }
}

/// Finder's texts in the language this process speaks.
pub fn finder_strings() -> &'static FinderStrings {
    match active_language() {
        Language::PtBr => &pt_br::FINDER,
        Language::EnUs => &en_us::FINDER,
    }
}

/// The desktop's texts in the language this process speaks.
pub fn desktop_strings() -> &'static DesktopStrings {
    desktop_strings_in(active_language())
}

pub const fn desktop_strings_in(lang: Language) -> &'static DesktopStrings {
    match lang {
        Language::PtBr => &pt_br::DESKTOP,
        Language::EnUs => &en_us::DESKTOP,
    }
}

/// Activity Monitor's texts in the language this process speaks.
pub fn activity_strings() -> &'static ActivityStrings {
    activity_strings_in(active_language())
}

pub const fn activity_strings_in(lang: Language) -> &'static ActivityStrings {
    match lang {
        Language::PtBr => &pt_br::ACTIVITY,
        Language::EnUs => &en_us::ACTIVITY,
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
            LanguagePreference::default().resolve(Language::PtBr),
            Language::EnUs,
            "English unless another is chosen, whatever Windows is in"
        );
        for lang in Language::ALL {
            assert_eq!(LanguagePreference::from(lang).resolve(Language::PtBr), lang);
            assert_eq!(ui_strings(lang).lang, lang);
        }
        assert_eq!(ui_strings(Language::PtBr).menu_file, "Arquivo");
        assert_eq!(ui_strings(Language::EnUs).menu_file, "File");
    }

    #[test]
    fn a_language_is_spoken_by_the_thread_it_is_scoped_to() {
        let folder = || finder_strings().folder;
        assert_eq!(folder(), "Folder");
        with_language(Language::PtBr, || {
            assert_eq!(folder(), "Pasta");
            assert_eq!(std::thread::spawn(folder).join().unwrap(), "Folder");
        });
        assert_eq!(folder(), "Folder");
    }

    #[test]
    fn texts_are_filled_in_the_order_each_language_wants() {
        assert_eq!(fill("{0} of {1}", &[&1, &"2"]), "1 of 2");
        assert_eq!(fill("{1} de {0}", &[&"maio", &5]), "5 de maio");
        // What is filled in is not read again, and a brace that asks for nothing stays.
        assert_eq!(fill("{0} {9} {x", &[&"{1}", &2]), "{1} {9} {x");
    }

    /// The `{0}`, `{1}`… a text asks for, in no order.
    fn asks_for(text: &str) -> Vec<&str> {
        let mut asks: Vec<&str> = text
            .split('{')
            .skip(1)
            .filter_map(|part| part.split_once('}').map(|(arg, _)| arg))
            .collect();
        asks.sort_unstable();
        asks
    }

    #[test]
    fn every_language_says_everything_and_asks_for_the_same() {
        let texts = |lang| {
            let mut all = settings_strings(lang).entries();
            all.extend(with_language(lang, || finder_strings().entries()));
            all.extend(with_language(lang, || desktop_strings().entries()));
            all.extend(activity_strings_in(lang).entries());
            all
        };
        let english = texts(Language::EnUs);
        for lang in Language::ALL {
            for ((name, text), (_, original)) in texts(lang).iter().zip(&english) {
                assert!(!text.trim().is_empty(), "{lang:?} says nothing for {name}");
                assert_eq!(asks_for(text), asks_for(original), "{lang:?}: {name}");
            }
        }
    }
}
