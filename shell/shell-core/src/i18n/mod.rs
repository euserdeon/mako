//! Everything Mako says, in every language it speaks.
//!
//! Each language is one file beside this one ([`en_us`], [`pt_br`]…) holding the same catalogs;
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

pub mod de_de;
pub mod en_us;
pub mod es_es;
pub mod format;
pub mod fr_fr;
pub mod it_it;
pub mod pt_br;

/// A language Mako speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    PtBr,
    #[default]
    EnUs,
    EsEs,
    FrFr,
    DeDe,
    ItIt,
}

impl Language {
    /// In the order a list of languages shows them: English, which it starts in, then by name.
    pub const ALL: [Self; 6] = [Self::EnUs, Self::DeDe, Self::EsEs, Self::FrFr, Self::ItIt, Self::PtBr];

    /// Resolves a Windows/BCP-47 locale tag (e.g. `"pt-BR"`, `"pt"`, `"en-US"`) to a supported `Language`.
    pub fn from_locale_tag(tag: &str) -> Self {
        let lower = tag.trim().to_ascii_lowercase();
        match lower.split(['-', '_']).next().unwrap_or_default() {
            "pt" => Self::PtBr,
            "es" => Self::EsEs,
            "fr" => Self::FrFr,
            "de" => Self::DeDe,
            "it" => Self::ItIt,
            _ => Self::EnUs,
        }
    }

    pub const fn code(self) -> &'static str {
        match self {
            Self::PtBr => "pt-BR",
            Self::EnUs => "en-US",
            Self::EsEs => "es-ES",
            Self::FrFr => "fr-FR",
            Self::DeDe => "de-DE",
            Self::ItIt => "it-IT",
        }
    }

    /// The language's name in itself, as a list of languages shows it.
    pub const fn native_name(self) -> &'static str {
        match self {
            Self::PtBr => "Portugu\u{ea}s",
            Self::EnUs => "English",
            Self::EsEs => "Espa\u{f1}ol",
            Self::FrFr => "Fran\u{e7}ais",
            Self::DeDe => "Deutsch",
            Self::ItIt => "Italiano",
        }
    }

    /// Whether the clock runs to 24 hours where the language is spoken.
    pub const fn uses_24h(self) -> bool {
        !matches!(self, Self::EnUs)
    }

    /// Whether `count` things are said as one: in French none is too ("0 page").
    pub const fn says_as_one(self, count: usize) -> bool {
        count == 1 || (count == 0 && matches!(self, Self::FrFr))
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
    EsEs,
    FrFr,
    DeDe,
    ItIt,
}

impl LanguagePreference {
    pub const fn resolve(self, system_lang: Language) -> Language {
        match self {
            Self::Auto => system_lang,
            Self::PtBr => Language::PtBr,
            Self::EnUs => Language::EnUs,
            Self::EsEs => Language::EsEs,
            Self::FrFr => Language::FrFr,
            Self::DeDe => Language::DeDe,
            Self::ItIt => Language::ItIt,
        }
    }
}

impl From<Language> for LanguagePreference {
    fn from(lang: Language) -> Self {
        match lang {
            Language::PtBr => Self::PtBr,
            Language::EnUs => Self::EnUs,
            Language::EsEs => Self::EsEs,
            Language::FrFr => Self::FrFr,
            Language::DeDe => Self::DeDe,
            Language::ItIt => Self::ItIt,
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

/// `count` things in the words for one or for many, whichever this process's language wants.
pub fn counted(count: usize, one: &str, many: &str) -> String {
    let words = if active_language().says_as_one(count) { one } else { many };
    fill(words, &[&count])
}

/// A name short enough for a menu, with its end kept.
pub fn short_name(name: &str) -> String {
    const MOST: usize = 28;
    let letters: Vec<char> = name.chars().collect();
    if letters.len() <= MOST {
        return name.to_string();
    }
    let start: String = letters[..MOST / 2].iter().collect();
    let end: String = letters[letters.len() - MOST / 2 + 1..].iter().collect();
    format!("{}\u{2026}{}", start.trim_end(), end.trim_start())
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

/// Expands a `catalog!` field's optional array length into `&'static str` or `[&'static str; N]`.
macro_rules! catalog_field_ty {
    () => {
        &'static str
    };
    ([$len:expr]) => {
        [&'static str; $len]
    };
}

/// Pushes a scalar or fixed-array `catalog!` field into the verification list.
macro_rules! catalog_push_entries {
    ($out:ident, $self:ident, $field:ident) => {
        $out.push((stringify!($field), $self.$field));
    };
    ($out:ident, $self:ident, $field:ident, [$len:expr]) => {
        for item in $self.$field {
            $out.push((stringify!($field), item));
        }
    };
}

/// Declares a catalog of texts and, for the tests, the list of them all.
///
/// Supports scalar `&'static str` entries, fixed-size `[&'static str; N]` arrays (`field: [N]`),
/// and an optional leading `lang: Language,` metadata field (`pub struct Name (lang) { ... }`).
macro_rules! catalog {
    (
        $(#[$doc:meta])*
        pub struct $name:ident {
            $(
                $(#[$fdoc:meta])*
                $field:ident $(: [$len:expr])?,
            )*
        }
    ) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy)]
        pub struct $name {
            $(
                $(#[$fdoc])*
                pub $field: $crate::i18n::catalog_field_ty!($([$len])?),
            )*
        }

        impl $name {
            /// Every text, with its name.
            #[allow(clippy::vec_init_then_push)]
            pub fn entries(&self) -> Vec<(&'static str, &'static str)> {
                let mut out = Vec::new();
                $(
                    $crate::i18n::catalog_push_entries!(out, self, $field $(, [$len])?);
                )*
                out
            }
        }
    };
    (
        $(#[$doc:meta])*
        pub struct $name:ident (lang) {
            $(
                $(#[$fdoc:meta])*
                $field:ident $(: [$len:expr])?,
            )*
        }
    ) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy)]
        pub struct $name {
            pub lang: $crate::i18n::Language,
            $(
                $(#[$fdoc])*
                pub $field: $crate::i18n::catalog_field_ty!($([$len])?),
            )*
        }

        impl $name {
            /// Every text, with its name.
            #[allow(clippy::vec_init_then_push)]
            pub fn entries(&self) -> Vec<(&'static str, &'static str)> {
                let mut out = Vec::new();
                $(
                    $crate::i18n::catalog_push_entries!(out, self, $field $(, [$len])?);
                )*
                out
            }
        }
    };
}

pub(crate) use catalog;
pub(crate) use catalog_field_ty;
pub(crate) use catalog_push_entries;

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
        general_tool_control,
        general_tool_control_hint,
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
        // The edge of the Dock's glass.
        dock_edge,
        dock_edge_light,
        dock_edge_around,
        dock_edge_top_and_foot,
        dock_edge_off,
        dock_edge_brightness,
        dock_edge_width,
        dock_edge_corners,
        dock_edge_square,
        dock_edge_round,
        dock_edge_reset,
        dock_edge_reset_hint,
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
        custom_icons_row,
        custom_icons_none,
        custom_icons_restore_all,
        windows,
        window_animations,
        window_animations_hint,
        top_scale,
        top_scale_hint,
        motion,
        reduce_motion,
        reduce_motion_hint,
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
        launcher_style,
        launcher_style_classic,
        launcher_style_bar,
        launcher_style_sidebar,
        launcher_style_spotlight,
        launcher_style_tahoe,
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
        defaults_finder_every_app,
        defaults_finder_every_app_hint,
        defaults_finder_system,
        defaults_finder_system_hint,
        defaults_activity_section,
        defaults_activity_shortcut,
        defaults_activity_shortcut_hint,
        defaults_calculator_key,
        defaults_calculator_key_hint,
        defaults_activity_system,
        defaults_activity_system_hint,
        defaults_media_section,
        defaults_media_system,
        defaults_media_system_hint,
        defaults_shell_section,
        defaults_emoji_section,
        defaults_emoji_key,
        defaults_emoji_key_hint,
        defaults_emoji_pack,
        /// `{0}` is how many megabytes there are to download.
        defaults_emoji_pack_free,
        /// `{0}` is how many megabytes they take.
        defaults_emoji_pack_here,
        /// `{0}` is how much of it is here, out of a hundred.
        defaults_emoji_pack_coming,
        defaults_emoji_pack_failed,
        defaults_emoji_noto,
        defaults_emoji_noto_hint,
        defaults_emoji_download,
        defaults_emoji_cancel,
        defaults_emoji_again,
        defaults_emoji_remove,
        defaults_clips_section,
        defaults_clips_key,
        defaults_clips_key_hint,
        defaults_clips_keep,
        /// In the order of `ClipKeep::ALL`.
        defaults_clips_keeps: [5],
        defaults_clips_restart,
        defaults_clips_restart_hint,
        defaults_clips_clear,
        defaults_clips_clear_hint,
        /// In place of the hint, once it is done.
        defaults_clips_cleared,
        defaults_clips_clear_button,
        defaults_reset_section,
        defaults_restore_windows,
        defaults_restore_windows_hint,
        defaults_restore_button,
        defaults_binary_missing,
        // Mission Control and Hot Corners (Desktop & Dock).
        mission_control,
        mission_control_group,
        mission_control_group_hint,
        mission_control_keys,
        mission_control_keys_hint,
        mission_control_keys_ctrl,
        mission_control_keys_ctrl_win,
        mission_control_keys_f3,
        mission_control_keys_none,
        mission_control_win_tab,
        mission_control_win_tab_hint,
        // Windows (Desktop & Dock): where new windows open, one app at a time.
        windows_new_section,
        windows_center_new,
        windows_center_new_hint,
        windows_size,
        windows_size_app,
        windows_size_mako,
        windows_size_percent,
        windows_center_maximized,
        windows_center_maximized_hint,
        windows_one_app,
        windows_one_app_hint,
        windows_one_app_dock,
        windows_one_app_dock_hint,
        hot_corners,
        hot_corner_top_left,
        hot_corner_top_right,
        hot_corner_bottom_left,
        hot_corner_bottom_right,
        hot_corner_nothing,
        hot_corner_app_windows,
        hot_corner_desktop,
        hot_corner_notification_center,
        hot_corner_launcher,
        hot_corner_lock_screen,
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
        date_added,
        sort_by,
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
        quick_look_one,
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
        // Groups and the columns of the list.
        last_opened,
        tags_column,
        use_groups,
        group_by,
        group_none,
        group_folders,
        group_volumes,
        group_applications,
        group_documents,
        group_pdfs,
        group_images,
        group_music,
        group_movies,
        group_code,
        group_archives,
        group_other,
        group_today,
        group_yesterday,
        group_last_7_days,
        group_last_30_days,
        group_no_date,
        group_over,
        group_between,
        group_under,
        group_no_tags,
        // View options.
        available_space,
        // Commands of the menus.
        open_in_new_window,
        close_other_tabs,
        extract,
        extract_failed,
        show_original,
        move_here,
        deselect_all,
        as_gallery,
        show_sidebar,
        show_status_bar,
        show_tab_bar,
        view_options,
        list_columns,
        text_size,
        icon_size,
        grid_spacing,
        spacing_tight,
        spacing_normal,
        spacing_wide,
        label_position,
        label_below,
        label_right,
        show_item_info,
        calculate_all_sizes,
        recent_folders,
        clear_menu,
        connect_to_server,
        network,
        recycle_bin,
        empty_bin,
        put_back,
        put_back_failed,
        show_clipboard,
        close_all_tabs,
        save_search,
        print_failed,
        // Files Windows looks for.
        original_not_found,
        // Disks.
        erase_disk,
        capacity,
        disk_available,
        disk_used,
        disk_format,
        optical_volume,
        // Finder
        empty,
        trash_is_empty,
        empty_trash_question,
        empty_trash_body,
        delete_question,
        delete_one_body,
        delete_many_body,
        delete_word,
        undo_trash,
        redo_trash,
        not_in_trash,
        // FinderStrings
        search_in,
        search_filter,
        search_save,
        any_kind,
        // FinderStrings
        summary_info,
        info_of,
        info_general,
        info_more,
        info_preview,
        info_pages,
        info_opened,
        info_bytes,
        info_measuring,
        info_locked,
        info_hidden,
        info_change_all,
        info_windows,
        // Copying and moving.
        copying_title,
        moving_title,
        copying_one,
        copying_many,
        moving_one,
        moving_many,
        transfer_preparing,
        clash_title,
        clash_title_many,
        clash_one,
        clash_many,
        keep_both,
        replace_word,
        stop_word,
        undo_copy,
        redo_copy,
        // Quick Actions, and what the Dock does for the Finder.
        quick_actions,
        turn_left,
        turn_right,
        create_pdf,
        convert_image,
        format_jpeg,
        format_png,
        picture_unknown,
        picture_failed,
        add_to_dock,
        dock_closed,
        // Modal File / Folder Picker footer.
        picker_open_title,
        picker_save_title,
        picker_choose_folder_title,
        picker_save_btn,
        picker_choose_btn,
        picker_save_as_label,
        picker_all_files,
        picker_invalid_name,
        picker_empty_name,
    }
}

catalog! {
    /// Complete localized copy for Mako Notes (`mako-notes.exe`).
    pub struct NotesStrings {
        app_name,
        // Sidebar & system folders
        sidebar_local_account,
        sidebar_all_notes,
        sidebar_notes_default,
        sidebar_quick_notes,
        sidebar_recently_deleted,
        sidebar_folders,
        sidebar_smart_folders,
        sidebar_tags,
        sidebar_all_tags,
        sidebar_attachments,
        sidebar_new_folder,
        sidebar_new_subfolder,
        sidebar_new_smart_folder,
        sidebar_delete_folder,
        sidebar_delete_smart_folder,
        sidebar_rename_tag,
        sidebar_delete_tag,
        sidebar_toggle,
        smart_folder_name_placeholder,
        smart_filter_last_7_days,
        smart_filter_no_tags,
        rename_placeholder,
        // Note list / gallery & counts
        note_count_one,
        note_count_many,
        no_additional_text,
        untitled_note,
        bucket_pinned,
        bucket_today,
        bucket_yesterday,
        bucket_last_7_days,
        bucket_last_30_days,
        view_as_list,
        view_as_gallery,
        sort_by,
        sort_date_edited,
        sort_date_created,
        sort_title,
        sort_newest_first,
        sort_oldest_first,
        sort_group_by_date,
        // Search & quick filters
        search_placeholder,
        search_clear,
        search_no_results,
        search_filter_checklists,
        search_filter_locked,
        search_filter_attachments,
        search_filter_drawings,
        search_filter_audio,
        search_filter_links,
        search_filter_pinned,
        // Toolbar & formatting
        new_note,
        format_title,
        format_heading,
        format_subheading,
        format_body,
        format_mono,
        format_quote,
        format_bold,
        format_italic,
        format_underline,
        format_strikethrough,
        format_highlight,
        format_bullet_list,
        format_dashed_list,
        format_numbered_list,
        format_checklist,
        format_table,
        table_add_row,
        table_delete_row,
        table_add_col,
        table_delete_col,
        table_convert_to_text,
        format_divider,
        format_link,
        format_attach,
        format_markup,
        format_record_audio,
        format_share,
        format_more,
        format_align_left,
        format_align_center,
        format_align_right,
        format_indent,
        format_outdent,
        format_clear_highlight,
        // Find & replace / links
        find_placeholder,
        replace_placeholder,
        find_match_count,
        find_no_matches,
        find_in_all_notes,
        find_replace,
        find_replace_all,
        link_placeholder,
        link_apply,
        link_remove,
        link_notes_section,
        // Highlight color names
        highlight_yellow,
        highlight_purple,
        highlight_pink,
        highlight_orange,
        highlight_mint,
        highlight_blue,
        // Context / edit actions
        action_pin,
        action_unpin,
        action_duplicate,
        action_lock,
        action_unlock,
        action_move_to,
        action_delete,
        action_restore,
        action_delete_permanently,
        action_empty_trash,
        action_rename,
        action_copy_as_markdown,
        action_paste_match_style,
        action_open_new_window,
        action_keep_on_top,
        action_export_markdown,
        action_export_pdf,
        action_import_markdown,
        // Metadata & states
        created_at,
        edited_at,
        empty_no_selection,
        empty_no_notes,
        empty_trash_notice,
        locked_note_title,
        locked_note_prompt,
        locked_wrong_password,
        unavailable_in_mako,
        // Drawing / Markup tools (macOS Tahoe 26)
        tool_lasso,
        tool_pen,
        tool_monoline,
        tool_marker,
        tool_pencil,
        tool_crayon,
        tool_fountain_pen,
        tool_reed,
        tool_watercolor,
        tool_eraser,
        tool_shapes,
        tool_text_box,
        tool_signature,
        shape_line,
        shape_arrow,
        shape_rect,
        shape_ellipse,
        markup_clear,
        markup_done,
        markup_save_signature,
        // Attachments Browser tabs
        att_photos,
        att_documents,
        att_pdfs,
        att_audio,
        att_drawings,
        att_links,
        // Smart Folders & settings
        smart_match_all,
        smart_match_any,
        settings_title,
        settings_new_note_start,
        settings_auto_sort_checklists,
        settings_math_results,
        settings_math_suggest,
        settings_math_insert,
        settings_math_off,
        settings_use_notes_yellow,
        settings_auto_lock_minutes,
        settings_fetch_link_previews,
        settings_quick_note_hotkey,
        // Audio
        audio_record,
        audio_pause,
        audio_play,
        audio_stop,
        audio_export_wav,
        audio_mic_unavailable,
        audio_recording_title,
        audio_transcript_unavailable,
        // Security, Export/Import & Window
        action_lock_note,
        action_unlock_note,
        action_export,
        action_import,
        lock_create_password,
        lock_hint_placeholder,
        lock_set_password_btn,
        lock_unlock_btn,
        // Dialog buttons
        cancel,
        save,
        confirm,
    }
}

catalog! {
    /// Complete localized copy for Mako Space (`mako-space.exe`).
    pub struct SpaceStrings {
        app_name,
        nav_launches,
        sidebar_providers,
        sidebar_all_providers,
        search_placeholder,
        filter_all,
        filter_confirmed,
        filter_reusable,
        refresh,
        refreshing,
        next_launch,
        upcoming_launches,
        launches_count,
        launches_loading_progress,
        updated_just_now,
        updated_minutes_ago,
        updated_hours_ago,
        next_sync_in_hm,
        next_sync_in_m,
        offline_cache_notice,
        rate_limited_notice,
        empty_loading,
        empty_no_results,
        empty_offline,
        retry,
        status_go,
        status_tbc,
        status_tbd,
        status_in_flight,
        status_success,
        status_failure,
        status_hold,
        status_partial_failure,
        status_deployed,
        status_live,
        btn_watch_live,
        btn_open_webcast,
        btn_open_map,
        btn_open_wiki,
        btn_open_link,
        section_mission,
        section_schedule,
        section_rocket,
        section_booster,
        section_spacecraft,
        section_provider,
        section_pad,
        section_timeline,
        section_updates,
        section_links,
        section_programs,
        field_mission_name,
        field_mission_type,
        field_orbit,
        field_customers,
        field_description,
        field_net_local,
        field_net_utc,
        field_window,
        field_precision,
        field_probability,
        field_weather,
        field_hold_reason,
        field_fail_reason,
        field_pad_turnaround,
        field_vehicle,
        field_family,
        field_variant,
        field_manufacturer,
        field_reusable,
        field_stages,
        field_height,
        field_diameter,
        field_launch_mass,
        field_leo_capacity,
        field_gto_capacity,
        field_thrust,
        field_maiden_flight,
        field_launch_cost,
        field_flight_record,
        field_landings_record,
        field_booster_serial,
        field_booster_flight,
        field_booster_reused,
        field_landing_attempt,
        field_landing_location,
        field_landing_type,
        field_spacecraft_name,
        field_spacecraft_serial,
        field_spacecraft_destination,
        field_spacecraft_crew,
        field_agency_name,
        field_agency_type,
        field_country,
        field_administrator,
        field_founded,
        field_pad_name,
        field_location,
        field_coordinates,
        field_timezone,
        field_pad_launches,
        field_year_attempts,
        yes,
        no,
        value_record_summary,
        value_record_streak,
        value_flight_number,
        value_reusable_badge,
        value_crew_count,
        cd_days,
        cd_hours,
        cd_minutes,
        cd_seconds,
        bento_orbit,
        bento_weather,
        bento_window,
        bento_vehicle,
        bento_success_rate,
        bento_tbd,
        map_loading,
        map_launches_from_pad,
        map_style_standard,
        map_style_satellite,
        map_style_hybrid,
    }
}

catalog! {
    /// What the desktop says: its menus, its stacks and what goes wrong there. The names are
    /// those of the macOS Finder.
    pub struct DesktopStrings {
        title,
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
    /// What Sonari, the web browser, says.
    pub struct SonariStrings {
        app_title,
        new_tab,
        address_placeholder,
        private_placeholder,
        runtime_missing,
        runtime_missing_detail,
        private_browsing,
        private_detail,
        not_secure,
        popup_blocked,
        page_crashed,
        suggest_top_hit,
        suggest_engine,
        suggest_library,
        downloads_title,
        downloads_clear,
        download_progress,
        download_progress_open,
        download_got,
        download_seconds,
        download_minutes,
        download_hours,
        download_paused,
        download_failed,
        download_canceled,
        download_show,
        download_stop,
        download_resume,
        download_remove,
        download_open,
        remove_download_items,
        when_sonari_quits,
        upon_success,
        decimal_mark,
        color_in_tab_bar,
        sidebar_saved,
        sec_appearance,
        sec_performance,
        sec_downloads,
        sec_languages,
        sec_accessibility,
        sec_system,
        sec_about,
        settings_search,
        settings_no_results,
        unavailable,
        opens_homepage,
        show_home_button,
        default_browser,
        make_default,
        sync,
        theme_mode,
        theme_device,
        theme_light,
        theme_dark,
        font_size,
        customize_fonts,
        tab_hover_preview,
        side_panel_position,
        manage_engines,
        password_manager,
        payment_methods,
        addresses,
        clear_browsing_data,
        clear_now,
        tracking_level,
        tracking_off,
        tracking_basic,
        tracking_balanced,
        tracking_strict,
        third_party_cookies,
        cookies_allow,
        cookies_block_private,
        cookies_block,
        privacy_guide,
        ad_privacy,
        safe_browsing,
        safe_standard,
        safe_off,
        enhanced_protection,
        https_first,
        manage_certificates,
        open_button,
        secure_dns,
        site_sensors,
        site_auto_downloads,
        site_file_editing,
        site_clipboard,
        site_fonts,
        site_midi,
        site_window_management,
        site_sound,
        site_images,
        site_pdf,
        site_insecure,
        site_ads,
        site_protected,
        site_usb,
        site_serial,
        site_hid,
        site_bluetooth,
        site_payments,
        site_xr,
        permissions_title,
        content_title,
        memory_saver,
        saver_off,
        saver_moderate,
        saver_balanced,
        saver_maximum,
        energy_saver,
        preload_pages,
        tab_warnings,
        memory_note,
        change_button,
        downloads_ask,
        downloads_show_done,
        page_language,
        language_mako,
        spell_check,
        translate,
        live_caption,
        focus_highlight,
        caret_browsing,
        tab_highlight,
        min_font_size,
        hardware_acceleration,
        proxy_settings,
        background_apps,
        user_agent,
        ua_default,
        ua_engine,
        reset_settings,
        reset_button,
        about_version,
        about_engine,
        about_updates,
        about_updates_value,
        developer_title,
        downloads_summary_active,
        downloads_summary_done,
        downloads_now,
        downloads_open_folder,
        downloads_clear_all,
        downloads_search,
        downloads_empty,
        downloads_empty_detail,
        downloads_no_match,
        download_pause,
        download_retry,
        download_speed,
        menu_show_downloads,
        download_remaining,
        import_title,
        import_action,
        import_file,
        import_choose,
        import_busy,
        import_done,
        import_locked,
        import_failed,
        import_none,
        import_the_file,
        import_note,
        browser_chrome,
        browser_edge,
        browser_brave,
        browser_vivaldi,
        browser_opera,
        browser_firefox,
        ask_allow,
        ask_dont_allow,
        ask_ok,
        ask_cancel,
        ask_leave,
        ask_stay,
        ask_sign_in,
        ask_says,
        ask_permission,
        ask_leave_title,
        ask_leave_message,
        ask_sign_in_title,
        ask_sign_in_message,
        ask_user,
        ask_password,
        perm_camera,
        perm_microphone,
        perm_location,
        perm_notifications,
        perm_sensors,
        perm_downloads,
        perm_files,
        perm_clipboard,
        perm_fonts,
        perm_midi,
        perm_windows,
        error_title,
        error_not_found,
        error_unreachable,
        error_timeout,
        error_offline,
        error_retry,
        pane_extensions,
        ext_add_title,
        ext_add,
        ext_can,
        ext_reach_all,
        ext_reach_sites,
        ext_perm_tabs,
        ext_perm_history,
        ext_perm_bookmarks,
        ext_perm_downloads,
        ext_perm_cookies,
        ext_perm_clipboard,
        ext_perm_notifications,
        ext_perm_native,
        ext_perm_none,
        ext_installed,
        ext_none,
        ext_enabled,
        ext_page,
        ext_open,
        ext_remove,
        ext_add_group,
        ext_store,
        ext_store_open,
        ext_store_note,
        ext_package,
        ext_folder,
        ext_choose,
        ext_from_browsers,
        ext_working,
        ext_added,
        ext_not_one,
        ext_download_failed,
        ext_unpack_failed,
        ext_refused,
        ext_private,
        ext_remove_row,
        find_placeholder,
        find_count,
        find_none,
        find_done,
        site_secure,
        site_not_secure,
        site_permissions,
        site_asked,
        site_data,
        site_cookie_count,
        site_counting,
        site_clear,
        site_cleared,
        site_all_settings,
        site_reset,
        site_info,
        site_all_count,
        ext_manage,
        ext_corner_empty,
        ext_corner_store,
        ext_off,
        tab_count,
        start_favorites,
        start_frequent,
        start_reading_list,
        start_recently_closed,
        start_no_favorites,
        sidebar_bookmarks,
        sidebar_reading_list,
        sidebar_history,
        sidebar_empty,
        history_today,
        history_yesterday,
        history_earlier,
        clear_history,
        history_title,
        history_search,
        history_all,
        history_week,
        history_month,
        history_summary,
        history_selected,
        history_remove_day,
        history_empty,
        history_empty_detail,
        history_no_match,
        history_day_named,
        history_day_year,
        history_clear_hour,
        history_clear_two_days,
        history_clear_all,
        history_show_all,
        start_customize,
        start_bg_title,
        start_bg_wallpaper,
        start_bg_space,
        start_bg_picture,
        start_bg_plain,
        start_soft,
        start_monitor,
        start_space_credit,
        start_space_credit_by,
        start_space_loading,
        monitor_title,
        monitor_memory,
        monitor_processes,
        monitor_cpu,
        monitor_frames,
        monitor_per_second,
        start_add_shortcut,
        shortcut_title,
        shortcut_name,
        shortcut_address,
        start_picture_row,
        start_soft_row,
        start_monitor_row,
        forms_note,
        reduce_motion_row,
        reduce_motion_note,
        engines_custom_title,
        engine_add,
        engine_note,
        engine_title,
        engine_address,
        unread,
        overview_title,
        menu_new_tab,
        menu_new_window,
        menu_new_private_window,
        menu_reload,
        menu_duplicate,
        menu_pin,
        menu_unpin,
        menu_mute,
        menu_unmute,
        menu_copy_link,
        menu_close_tab,
        menu_close_others,
        menu_close_right,
        menu_show_all_tabs,
        menu_reopen_tab,
        menu_zoom_in,
        menu_zoom_out,
        menu_actual_size,
        menu_zoom_level,
        menu_find,
        menu_print,
        menu_save_as,
        menu_site_settings,
        menu_web_inspector,
        menu_settings,
        menu_show_sidebar,
        menu_hide_sidebar,
        menu_show_favorites_bar,
        menu_hide_favorites_bar,
        menu_show_status_bar,
        menu_hide_status_bar,
        menu_clear_history,
        menu_add_favorite,
        menu_remove_favorite,
        menu_add_reading_list,
        menu_email_link,
        menu_open,
        menu_open_new_tab,
        menu_delete,
        menu_mark_read,
        menu_remove,
        pane_general,
        pane_tabs,
        pane_autofill,
        pane_search,
        pane_security,
        pane_privacy,
        pane_websites,
        pane_advanced,
        opens_with,
        opens_new_window,
        opens_new_private_window,
        opens_last_session,
        new_windows_open_with,
        new_tabs_open_with,
        page_start,
        page_homepage,
        page_empty,
        page_same,
        homepage,
        set_to_current_page,
        remove_history_items,
        after_one_day,
        after_one_week,
        after_two_weeks,
        after_one_month,
        after_one_year,
        manually,
        download_location,
        downloads_folder,
        choose_folder,
        open_safe_files,
        tab_layout,
        layout_separate,
        layout_compact,
        always_show_titles,
        pages_in_tabs,
        never,
        automatically,
        always,
        ctrl_click_tab,
        new_tab_active,
        ctrl_number_tabs,
        website_icons,
        autofill_forms,
        autofill_passwords,
        autofill_caption,
        search_engine,
        engine_suggestions,
        sonari_suggestions,
        preload_top_hit,
        show_start_page,
        fraud_warning,
        javascript,
        prevent_tracking,
        manage_data,
        site_page_zoom,
        site_auto_play,
        site_camera,
        site_microphone,
        site_location,
        site_notifications,
        site_pop_ups,
        when_visiting_other,
        configured_websites,
        allow_all_auto_play,
        stop_media_with_sound,
        never_auto_play,
        ask,
        deny,
        allow,
        block_and_notify,
        block,
        no_configured_websites,
        show_full_address,
        show_develop,
        show_favorites_bar,
        show_status_bar,
        restart_note,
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

catalog! {
    /// What the menus of the apps say that keep theirs to themselves (`app_menus::listed`).
    pub struct AppMenuStrings {
        // The names of menus
        menu_history,
        menu_bookmarks,
        menu_favorites,
        menu_tabs,
        menu_tools,
        menu_selection,
        menu_run,
        menu_voice,
        menu_playback,
        menu_insert,
        menu_format,
        menu_data,
        menu_slide_show,

        /// In a menu the app left empty.
        nothing_here,

        // Files, tabs and windows
        new_tab,
        new_private_window,
        reopen_tab,
        close_tab,
        duplicate_tab,
        next_tab,
        previous_tab,
        close_pane,
        new_file,
        open_file,
        open_location,
        save_as,
        save_all,
        save_page_as,
        close_editor,
        reopen_editor,
        upload_file,
        settings,

        // Editing
        find_next,
        find_previous,
        replace,
        find_in_files,
        replace_in_files,
        format_document,
        time_and_date,
        copy_line_up,
        copy_line_down,
        move_line_up,
        move_line_down,
        next_occurrence,
        all_occurrences,

        // What is shown
        reload,
        reload_anew,
        bookmarks_bar,
        favorites_bar,
        sidebar,
        page_source,
        developer_tools,
        command_palette,
        view_explorer,
        view_source_control,
        view_run,
        view_problems,
        word_wrap,
        extensions,
        downloads,
        task_manager,

        // Where to go
        back,
        forward,
        home_page,
        all_history,
        clear_browsing,
        bookmark_page,
        bookmark_all,
        all_bookmarks,
        /// Of the days, weeks or months a calendar shows.
        previous,
        next,
        enclosing_folder,
        go_to_file,
        go_to_line,
        go_to_symbol,
        go_to_definition,
        go_to_references,
        next_problem,
        previous_problem,

        // Running code
        start_debugging,
        run_without_debugging,
        breakpoint,
        run_build_task,

        // Talking
        new_server,
        pinned_messages,
        inbox,
        member_list,
        find_conversation,
        previous_channel,
        next_channel,
        previous_unread,
        next_unread,
        mute,
        deafen,

        // Listening
        library_sidebar,
        now_playing_view,
        filter,
        shuffle,
        repeat,
        like_song,
        search,
        now_playing,
        queue,
        liked_songs,
        playlists,
        podcasts,
        artists,
        albums,
        audiobooks,
        made_for_you,
        new_releases,
        charts,
    }
}

catalog! {
    /// What Mako Media says.
    pub struct MediaStrings {
        app_title,
        open_file,
        open_subtitle,
        empty_title,
        empty_hint,
        play,
        pause,
        stop,
        previous,
        next,
        mute,
        unmute,
        fullscreen,
        exit_fullscreen,
        step_frame_forward,
        step_frame_backward,
        menu_audio_track,
        menu_subtitle_track,
        menu_subtitles_off,
        menu_load_subtitle,
        menu_speed,
        speed_normal,
        menu_aspect_ratio,
        aspect_auto,
        aspect_fill,
        aspect_stretch,
        aspect_16_9,
        aspect_4_3,
        aspect_21_9,
        menu_repeat,
        repeat_off,
        repeat_all,
        repeat_one,
        menu_shuffle,
        menu_av_offset,
        menu_subtitle_delay,
        offset_reset,
        offset_ms_value,
        menu_hardware_decode,
        menu_chapters,
        menu_playlist,
        status_loading,
        status_buffering,
        status_ended,
        status_software_fallback,
        error_not_found,
        error_unsupported_format,
        error_open_failed,
        error_decode_failed,
        error_audio_unavailable,
        track_numbered,
        chapter_numbered,
        filter_media_files,
        filter_subtitle_files,
    }
}

catalog! {
    /// What Mako Calculator says.
    pub struct CalculatorStrings {
        app_name,
        mode_basic,
        mode_scientific,
        mode_programmer,
        mode_convert,
        mode_math_notes,
        mode_rpn,
        error_undefined,
        error_generic,
        history_title,
        history_empty,
        history_today,
        history_yesterday,
        history_last_7_days,
        history_last_30_days,
        history_copy_expr,
        history_copy_result,
        history_send_notes,
        history_delete_item,
        history_clear_all,
        delete_one_title,
        delete_all_title,
        delete_body,
        cancel,
        delete_confirm,
        menu_calc,
        menu_export_history,
        menu_copy_result,
        menu_copy_expr,
        menu_clear,
        menu_clear_all,
        menu_show_history,
        menu_thousands,
        menu_decimal_places,
        decimal_auto,
        menu_always_on_top,
        menu_shortcuts,
        about_calc,
        export_filter_txt,
        tooltip_history,
        tooltip_mode,
        tooltip_trash,
        tooltip_overflow,
        tooltip_swap_units,
        fn_sin,
        fn_cos,
        fn_tan,
        fn_asin,
        fn_acos,
        fn_atan,
        fn_sinh,
        fn_cosh,
        fn_tanh,
        fn_asinh,
        fn_acosh,
        fn_atanh,
        label_rand,
        label_rad,
        label_deg,
        tip_second,
        tip_square,
        tip_cube,
        tip_pow,
        tip_exp,
        tip_pow10,
        tip_pow2,
        tip_log_y,
        tip_log2,
        tip_reciprocal,
        tip_sqrt,
        tip_cbrt,
        tip_yroot,
        tip_ln,
        tip_log10,
        tip_factorial,
        tip_ee,
        tip_rand,
        tip_mc,
        tip_m_plus,
        tip_m_minus,
        tip_mr,
        tip_angle,
        prog_show_binary,
        prog_hide_binary,
        prog_signed,
        prog_unsigned,
        prog_ascii,
        prog_unicode,
        prog_char_off,
        prog_byte_flip,
        prog_word_flip,
        prog_base_hex,
        prog_base_dec,
        prog_base_oct,
        prog_base_bin,
        prog_bits_fmt,
        cat_angle,
        cat_area,
        cat_currency,
        cat_data,
        cat_energy,
        cat_force,
        cat_fuel,
        cat_length,
        cat_power,
        cat_pressure,
        cat_speed,
        cat_temperature,
        cat_time,
        cat_volume,
        cat_weight,
        currency_approx_note,
        currency_refresh,
        currency_offline,
        currency_updated_fmt,
        rpn_drop,
        shortcuts_title,
        shortcut_modes,
        shortcut_convert,
        shortcut_math_notes,
        shortcut_history,
        shortcut_rpn,
        shortcut_binary,
        shortcut_clear_all,
        shortcut_always_on_top,
    }
}

catalog! {
    /// Complete localized copy for the Mako top menu bar, dropdown menus, panels, and dialogs.
    pub struct UiStrings (lang) {
        // Top-level horizontal menus
        menu_file,
        menu_edit,
        menu_view,
        menu_go,
        menu_window,
        menu_help,

        // Mako menu
        about_mako,
        mako_preferences,
        appearance,
        theme_light,
        theme_dark,
        theme_dynamic_light,
        theme_dynamic_dark,
        force_quit,
        activity_monitor,
        sleep,
        restart,
        shutdown,
        lock_screen,
        quit_mako_restore,
        key_space,

        // App lifecycle menu
        about_prefix,
        hide_prefix,
        hide_others,
        show_all,
        quit_prefix,

        // File menu
        new_finder_window,
        new_window,
        new_folder,
        open,
        save,
        print,
        get_info,
        close_window,

        // Edit menu
        undo,
        redo,
        cut,
        copy,
        paste,
        select_all,
        find,

        // View menu
        as_icons,
        as_list,
        as_columns,
        show_hidden_files,
        refresh,
        zoom_in,
        zoom_out,
        actual_size,
        toggle_fullscreen,

        // Go menu
        go_recents,
        go_home,
        go_desktop,
        go_documents,
        go_downloads,
        go_pictures,
        go_music,
        go_this_pc,
        go_terminal,

        // Window menu
        minimize,
        maximize_restore,
        tile_left,
        tile_right,
        center_window,
        bring_all_to_front,

        // Help menu
        mako_shortcuts,
        mako_search,

        // Battery panel
        battery_title,
        power_source_battery,
        power_source_ac,
        charging,
        fully_charged,
        calculating_time,
        remaining_suffix,
        power_mode_label,
        power_saver,
        power_balanced,
        power_performance,

        // Network panel
        wifi_title,
        ethernet_title,
        connected_label,
        ethernet_connected,
        disconnected,
        connected,
        available_networks,
        no_networks_found,
        network_settings,
        wifi_off,

        // Spotlight Search
        search_placeholder,
        search_calculator,
        search_converter,
        search_currency_approx,
        search_open_window,
        search_clipboard_category,
        search_apps,
        search_folders,
        search_recent,
        search_copy_hint,
        search_no_results,
        search_timer_start,
        search_timer_start_named,
        search_timer_subtitle,
        search_timer_running,
        search_timer_paused,
        search_timer_pause_hint,
        search_timer_resume_hint,
        search_alarm_create,
        search_alarm_create_named,
        search_alarm_subtitle,
        search_event_create,
        search_event_subtitle,
        search_event_open_hint,
        search_action_category,
        search_settings_category,
        search_action_light_mode,
        search_action_dark_mode,
        search_action_auto_mode,
        search_action_toggle_dnd,
        search_action_empty_trash,
        search_action_clear_clipboard,
        search_action_lock_screen,
        search_action_sleep,
        search_action_mission_control,
        // Mission Control's Spaces: a desktop's name when Windows has none for it ({0}: its number).
        space_name,
        search_action_open_calendar,
        search_action_open_timers,
        search_action_open_alarms,
        search_action_open_stopwatch,
        search_action_open_world_clock,
        search_action_open_activity_monitor,
        search_footer_hint,

        // Menu Bar Live Timer & Agenda Popover
        menubar_live_title,
        menubar_live_quick_timers,
        menubar_live_active_timers,
        menubar_live_no_timers,
        menubar_live_up_next,
        menubar_live_no_events,
        menubar_live_open_calendar,
        menubar_live_open_timers,
        menubar_live_plus_one_min,
        menubar_live_now,
        island_copied,
        island_cpu,
        island_memory,
        island_ram,
        island_video,
        island_timer,
        island_next,
        island_nothing_next,
        island_last_copied,
        island_nothing_copied,
        island_nothing_plays,
        island_lyrics_search,
        island_no_lyrics,
        island_lyrics_offline,
        island_output,
        island_in_tray,
        island_tray,
        island_drop_here,
        island_alarm,
        island_open,
        island_dismiss,
        menubar_live_in_minutes,
        menubar_live_in_hours_mins,
        menubar_live_in_hours,

        // Control Center
        control_center_title,
        bluetooth,
        focus_dnd,
        dnd_on,
        dnd_off,
        on_label,
        off_label,
        display_brightness,
        brightness_unavailable,
        sound_volume,
        muted_label,
        output_device,
        sound_settings,
        now_playing,
        nothing_playing,
        cc_nearby_title,
        cc_nearby_detail_title,
        cc_nearby_my_devices,
        cc_nearby_everyone,
        cc_nearby_settings,
        cc_edit_controls,
        cc_searching,
        cc_devices,
        cc_no_devices,
        cc_bluetooth_settings,
        cc_wifi_settings,
        cc_dark_mode,
        cc_display_settings,
        cc_output,
        cc_focus_settings,
        cc_not_available_yet,

        // Calendar & Notifications panel
        today,
        notifications_agenda,
        open_notifications,
        open_calendar_settings,

        // Dialogs (About, Preferences, Force Quit, Power Confirm, Shortcuts)
        version_label,
        system_label,
        processor_label,
        memory_label,
        display_label,
        close_btn,
        cancel_btn,
        confirm_btn,
        ok_btn,
        force_quit_title,
        force_quit_subtitle,
        force_quit_btn,
        no_open_apps,
        confirm_sleep_title,
        confirm_sleep_body,
        confirm_restart_title,
        confirm_restart_body,
        confirm_shutdown_title,
        confirm_shutdown_body,

        // Whether tools may control a Mako that runs as an administrator
        allow_tools_title,
        allow_tools_body,
        allow_tools_yes,
        allow_tools_no,

        // What `mako-ctl` says on the command line
        ctl_usage,
        ctl_off,
        ctl_no_answer,
        ctl_still_running,
        ctl_not_back,
        shortcuts_title,
        shortcut_window_switcher,
        // The emoji picker
        emoji_title,
        emoji_search,
        emoji_recent,
        /// In the order of `EmojiGroup::ALL`.
        emoji_groups: [8],
        emoji_none,
        /// In the order of `emoji_symbols()`.
        emoji_symbols: [5],
        /// The buttons that show the other groups' own.
        emoji_more,
        emoji_settings,
        emoji_3d,
        /// Under its name: how much there is to download.
        emoji_3d_about,
        emoji_3d_download,
        emoji_3d_coming,
        emoji_3d_failed,
        emoji_3d_again,
        // The clipboard (Win+V)
        clips_search,
        clips_pinned,
        clips_yesterday,
        clips_earlier,
        clips_text,
        clips_link,
        clips_image,
        clips_file,
        clips_files,
        clips_now,
        /// `{0}` is how many.
        clips_minutes_ago,
        /// Under files that were deleted or moved since.
        clips_gone,
        clips_more,
        clips_paste,
        clips_paste_plain,
        clips_copy,
        clips_pin,
        clips_unpin,
        clips_open_link,
        clips_reveal,
        clips_delete,
        clips_clear,
        clips_settings,
        /// The launcher, as the Dock's menu names it.
        launcher,
        launcher_search,
        launcher_most_used,
        launcher_recent_files,
        launcher_all_apps,
        launcher_power,
        /// The user's own account, and what can be done with it.
        launcher_account,
        launcher_account_settings,
        sign_out,
        confirm_sign_out_title,
        confirm_sign_out_body,
        /// While the apps on this PC are still being looked for.
        launcher_no_apps,
        launcher_no_recent_files,
        launcher_files_more,
        launcher_kind_all,
        launcher_kind_create,
        launcher_kind_games,
        launcher_kind_chat,
        launcher_kind_internet,
        launcher_kind_work,
        launcher_kind_tools,
        launcher_files_all,
        launcher_files_images,
        launcher_files_documents,
        launcher_files_folders,
        launcher_files_none,
        launcher_actions_hint,
        launcher_action_timer,
        /// Under the timer's number of minutes.
        launcher_action_minutes,
        launcher_action_stopwatch,
        launcher_action_calendar,
        launcher_action_capture,
        launcher_action_look,
        launcher_action_wallpaper,
        launcher_action_trash,
        launcher_trash_empty,
        launcher_action_dnd,
        launcher_action_customize,
        launcher_action_dock,
        launcher_clipboard_hint,
        launcher_clipboard_empty,
        launcher_clipboard_off,
        launcher_clipboard_clear,
        shortcut_window_tiling,
        shortcut_finder_goto,
        shortcut_finder_bars,
        shortcut_finder_quicklook,
        shortcut_finder_ops,
        welcome_menu,
        welcome_title,
        welcome_subtitle,
        welcome_spotlight_title,
        welcome_spotlight_desc,
        welcome_windows_title,
        welcome_windows_desc,
        welcome_apps_title,
        welcome_apps_desc,
        welcome_recovery_title,
        welcome_recovery_desc,
        welcome_open_settings,
        welcome_get_started,
        dock_menu_settings,
        dock_menu_replace_taskbar,
        dock_menu_autostart,
        dock_menu_pin,
        dock_menu_unpin,
        dock_menu_remove_recent,
        dock_menu_show,
        dock_menu_show_all_windows,
        dock_menu_minimize_all,
        dock_menu_close,
        dock_menu_close_all,
        dock_menu_quit,
        dock_trash,
        dock_menu_open,
        dock_menu_empty_trash,
        dock_menu_add_folder,
        dock_menu_change_icon,
        dock_menu_restore_icon,
        custom_icon_choose_title,
        custom_icon_pictures,
        custom_icon_error_title,
        custom_icon_error_unreadable,
        custom_icon_error_keep,

        // Dock Stacks (pinned folders)
        stack_sort_by,
        stack_sort_name,
        stack_sort_date_modified,
        stack_sort_date_created,
        stack_sort_kind,
        stack_display_as,
        stack_display_folder,
        stack_display_stack,
        stack_view_as,
        stack_view_auto,
        stack_view_fan,
        stack_view_grid,
        stack_view_list,
        stack_open_in_finder,
        stack_remove_from_dock,
        stack_empty,
        stack_empty_hint,
        stack_missing,
        stack_missing_hint,
        stack_more_in_finder,
        stack_item_count_one,
        stack_item_count_many,

        // Floating System HUD (Volume / Mute / Brightness)
        hud_volume,
        hud_muted,
        hud_brightness,

        // Liquid Glass Alt+Tab Window Switcher
        switcher_minimized,

        // System Tray popover & pinned bar menu
        tray_title,
        tray_empty,
        tray_empty_hint,
        tray_open_windows,
        tray_pin_bar,
        tray_unpin_bar,
        tray_open_app,
        tray_native_menu,
        tray_open_panel,
        tray_pinned_section,
        tray_hidden_section,
        tray_hint,

        // Calendar names
        weekdays_short: [7],
        weekdays_letter: [7],
        weekdays_full: [7],
        months_short: [12],
        months_full: [12],
    }
}

#[inline]
pub const fn ui_strings(lang: Language) -> &'static UiStrings {
    match lang {
        Language::PtBr => &pt_br::SHELL,
        Language::EnUs => &en_us::SHELL,
        Language::EsEs => &es_es::SHELL,
        Language::FrFr => &fr_fr::SHELL,
        Language::DeDe => &de_de::SHELL,
        Language::ItIt => &it_it::SHELL,
    }
}

pub const fn app_menu_strings(lang: Language) -> &'static AppMenuStrings {
    match lang {
        Language::PtBr => &pt_br::APP_MENUS,
        Language::EnUs => &en_us::APP_MENUS,
        Language::EsEs => &es_es::APP_MENUS,
        Language::FrFr => &fr_fr::APP_MENUS,
        Language::DeDe => &de_de::APP_MENUS,
        Language::ItIt => &it_it::APP_MENUS,
    }
}

pub const fn settings_strings(lang: Language) -> &'static SettingsStrings {
    match lang {
        Language::PtBr => &pt_br::SETTINGS,
        Language::EnUs => &en_us::SETTINGS,
        Language::EsEs => &es_es::SETTINGS,
        Language::FrFr => &fr_fr::SETTINGS,
        Language::DeDe => &de_de::SETTINGS,
        Language::ItIt => &it_it::SETTINGS,
    }
}

/// Finder's texts in the language this process speaks.
pub fn finder_strings() -> &'static FinderStrings {
    finder_strings_in(active_language())
}

pub const fn finder_strings_in(lang: Language) -> &'static FinderStrings {
    match lang {
        Language::PtBr => &pt_br::FINDER,
        Language::EnUs => &en_us::FINDER,
        Language::EsEs => &es_es::FINDER,
        Language::FrFr => &fr_fr::FINDER,
        Language::DeDe => &de_de::FINDER,
        Language::ItIt => &it_it::FINDER,
    }
}

/// The desktop's texts in the language this process speaks.
pub fn desktop_strings() -> &'static DesktopStrings {
    desktop_strings_in(active_language())
}

/// Mako Notes' texts in the language this process speaks.
pub fn notes_strings() -> &'static NotesStrings {
    notes_strings_in(active_language())
}

pub const fn notes_strings_in(lang: Language) -> &'static NotesStrings {
    match lang {
        Language::PtBr => &pt_br::NOTES,
        Language::EnUs => &en_us::NOTES,
        Language::EsEs => &es_es::NOTES,
        Language::FrFr => &fr_fr::NOTES,
        Language::DeDe => &de_de::NOTES,
        Language::ItIt => &it_it::NOTES,
    }
}

/// Mako Space's texts in the chosen language.
pub const fn space_strings(lang: Language) -> &'static SpaceStrings {
    match lang {
        Language::PtBr => &pt_br::SPACE,
        Language::EnUs => &en_us::SPACE,
        Language::EsEs => &es_es::SPACE,
        Language::FrFr => &fr_fr::SPACE,
        Language::DeDe => &de_de::SPACE,
        Language::ItIt => &it_it::SPACE,
    }
}

pub const fn desktop_strings_in(lang: Language) -> &'static DesktopStrings {
    match lang {
        Language::PtBr => &pt_br::DESKTOP,
        Language::EnUs => &en_us::DESKTOP,
        Language::EsEs => &es_es::DESKTOP,
        Language::FrFr => &fr_fr::DESKTOP,
        Language::DeDe => &de_de::DESKTOP,
        Language::ItIt => &it_it::DESKTOP,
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
        Language::EsEs => &es_es::ACTIVITY,
        Language::FrFr => &fr_fr::ACTIVITY,
        Language::DeDe => &de_de::ACTIVITY,
        Language::ItIt => &it_it::ACTIVITY,
    }
}

pub const fn sonari_strings_in(lang: Language) -> &'static SonariStrings {
    match lang {
        Language::PtBr => &pt_br::SONARI,
        Language::EnUs => &en_us::SONARI,
        Language::EsEs => &es_es::SONARI,
        Language::FrFr => &fr_fr::SONARI,
        Language::DeDe => &de_de::SONARI,
        Language::ItIt => &it_it::SONARI,
    }
}

/// Mako Media's texts in the language this process speaks.
pub fn media_strings() -> &'static MediaStrings {
    media_strings_in(active_language())
}

pub const fn media_strings_in(lang: Language) -> &'static MediaStrings {
    match lang {
        Language::PtBr => &pt_br::MEDIA,
        Language::EnUs => &en_us::MEDIA,
        Language::EsEs => &es_es::MEDIA,
        Language::FrFr => &fr_fr::MEDIA,
        Language::DeDe => &de_de::MEDIA,
        Language::ItIt => &it_it::MEDIA,
    }
}

/// Mako Calculator's texts in the language this process speaks.
pub fn calculator_strings() -> &'static CalculatorStrings {
    calculator_strings_in(active_language())
}

pub const fn calculator_strings_in(lang: Language) -> &'static CalculatorStrings {
    match lang {
        Language::PtBr => &pt_br::CALCULATOR,
        Language::EnUs => &en_us::CALCULATOR,
        Language::EsEs => &es_es::CALCULATOR,
        Language::FrFr => &fr_fr::CALCULATOR,
        Language::DeDe => &de_de::CALCULATOR,
        Language::ItIt => &it_it::CALCULATOR,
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
        assert_eq!(Language::from_locale_tag("es-419"), Language::EsEs);
        assert_eq!(Language::from_locale_tag("fr-CA"), Language::FrFr);
        assert_eq!(Language::from_locale_tag("de"), Language::DeDe);
        assert_eq!(Language::from_locale_tag("it_CH"), Language::ItIt);
        // Filipino is no French, and one Mako does not speak is said in English.
        assert_eq!(Language::from_locale_tag("fil-PH"), Language::EnUs);
        assert_eq!(Language::from_locale_tag("ja-JP"), Language::EnUs);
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
            assert_eq!(crate::calendar::calendar_strings(lang).lang, lang);
            assert_eq!(Language::from_locale_tag(lang.code()), lang);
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
    fn what_is_counted_takes_the_words_of_its_language() {
        let pages = |count| counted(count, "{0} page", "{0} pages");
        assert_eq!([pages(0), pages(1), pages(2)], ["0 pages", "1 page", "2 pages"]);
        with_language(Language::FrFr, || {
            assert_eq!([pages(0), pages(1), pages(2)], ["0 page", "1 page", "2 pages"]);
        });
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
            all.extend(notes_strings_in(lang).entries());
            all.extend(space_strings(lang).entries());
            all.extend(sonari_strings_in(lang).entries());
            all.extend(media_strings_in(lang).entries());
            all.extend(calculator_strings_in(lang).entries());
            all.extend(ui_strings(lang).entries());
            all.extend(crate::calendar::calendar_strings(lang).entries());
            all
        };
        let english = texts(Language::EnUs);
        for lang in Language::ALL {
            for ((name, text), (_, original)) in texts(lang).iter().zip(&english) {
                let allowed_whitespace_joiner = *name == "day_month_joiner" && !text.is_empty();
                assert!(
                    !text.trim().is_empty() || allowed_whitespace_joiner,
                    "{lang:?} says nothing for {name}"
                );
                assert_eq!(asks_for(text), asks_for(original), "{lang:?}: {name}");
            }
        }
    }
}
