//! Mako Calculator glass popup menus (*One menu, Mako's*).
//!
//! Every command list (Mode picker, History item context menu, Overflow menu) routes through
//! [`show_glass_menu`] with [`GlassMenuEntry`] and [`GlassBackdropContext::default()`] so it
//! shares the Dock's `tidal-glass` material with zero D3D11 overhead.

use calc_core::CalcMode;
use shell_core::i18n::calculator_strings_in;
use shell_core::{DockTheme, Language, ScreenRect};

use crate::glass_menu::{
    AnchorPlacement, GlassBackdropContext, GlassMenuEntry, GlassMenuIcon, show_glass_menu,
};

pub(crate) const CMD_MODE_BASIC: u32 = 1;
pub(crate) const CMD_MODE_SCIENTIFIC: u32 = 2;
pub(crate) const CMD_MODE_PROGRAMMER: u32 = 3;
pub(crate) const CMD_TOGGLE_CONVERT: u32 = 4;
pub(crate) const CMD_MATH_NOTES: u32 = 5;

pub(crate) const CMD_HIST_COPY_EXPR: u32 = 10;
pub(crate) const CMD_HIST_COPY_RESULT: u32 = 11;
pub(crate) const CMD_HIST_SEND_NOTES: u32 = 12;
pub(crate) const CMD_HIST_DELETE: u32 = 13;

pub(crate) const CMD_OVERFLOW_HISTORY: u32 = 20;
pub(crate) const CMD_OVERFLOW_CLEAR_ALL: u32 = 21;
pub(crate) const CMD_TOGGLE_RPN: u32 = 22;

/// Builds the Mode selector entries (`Basic`, `Scientific`, `Programmer`, `Convert`, `Math Notes`).
/// Modes arriving in Etapas 3–5 remain visibly dimmed until implemented.
pub(crate) fn mode_menu_entries(
    lang: Language,
    active_mode: CalcMode,
    convert_enabled: bool,
    rpn_enabled: bool,
) -> Vec<GlassMenuEntry> {
    let t = calculator_strings_in(lang);
    vec![
        GlassMenuEntry::Item {
            id: CMD_MODE_BASIC,
            label: t.mode_basic.to_string(),
            icon: GlassMenuIcon::None,
            shortcut_text: Some("Ctrl+1".to_string()),
            checked: active_mode == CalcMode::Basic && !convert_enabled,
            destructive: false,
            enabled: true,
        },
        GlassMenuEntry::Item {
            id: CMD_MODE_SCIENTIFIC,
            label: t.mode_scientific.to_string(),
            icon: GlassMenuIcon::None,
            shortcut_text: Some("Ctrl+2".to_string()),
            checked: active_mode == CalcMode::Scientific && !convert_enabled,
            destructive: false,
            enabled: true,
        },
        GlassMenuEntry::Item {
            id: CMD_MODE_PROGRAMMER,
            label: t.mode_programmer.to_string(),
            icon: GlassMenuIcon::None,
            shortcut_text: Some("Ctrl+3".to_string()),
            checked: active_mode == CalcMode::Programmer,
            destructive: false,
            enabled: false,
        },
        GlassMenuEntry::Separator,
        GlassMenuEntry::Item {
            id: CMD_TOGGLE_CONVERT,
            label: t.mode_convert.to_string(),
            icon: GlassMenuIcon::None,
            shortcut_text: Some("Ctrl+Alt+C".to_string()),
            checked: convert_enabled,
            destructive: false,
            enabled: false,
        },
        GlassMenuEntry::Item {
            id: CMD_MATH_NOTES,
            label: t.mode_math_notes.to_string(),
            icon: GlassMenuIcon::File,
            shortcut_text: Some("Ctrl+Alt+M".to_string()),
            checked: false,
            destructive: false,
            enabled: false,
        },
        GlassMenuEntry::Separator,
        GlassMenuEntry::Item {
            id: CMD_TOGGLE_RPN,
            label: t.mode_rpn.to_string(),
            icon: GlassMenuIcon::None,
            shortcut_text: Some("Ctrl+R".to_string()),
            checked: rpn_enabled,
            destructive: false,
            enabled: active_mode != CalcMode::Programmer && !convert_enabled,
        },
    ]
}

/// Builds the History item context menu (`Copy Expression`, `Copy Result`, `Send to Math Notes`, `Delete`).
pub(crate) fn history_context_entries(lang: Language) -> Vec<GlassMenuEntry> {
    let t = calculator_strings_in(lang);
    vec![
        GlassMenuEntry::Item {
            id: CMD_HIST_COPY_EXPR,
            label: t.history_copy_expr.to_string(),
            icon: GlassMenuIcon::Copy,
            shortcut_text: None,
            checked: false,
            destructive: false,
            enabled: true,
        },
        GlassMenuEntry::Item {
            id: CMD_HIST_COPY_RESULT,
            label: t.history_copy_result.to_string(),
            icon: GlassMenuIcon::Copy,
            shortcut_text: None,
            checked: false,
            destructive: false,
            enabled: true,
        },
        GlassMenuEntry::Item {
            id: CMD_HIST_SEND_NOTES,
            label: t.history_send_notes.to_string(),
            icon: GlassMenuIcon::File,
            shortcut_text: None,
            checked: false,
            destructive: false,
            enabled: false,
        },
        GlassMenuEntry::Separator,
        GlassMenuEntry::Item {
            id: CMD_HIST_DELETE,
            label: t.history_delete_item.to_string(),
            icon: GlassMenuIcon::Trash,
            shortcut_text: Some("Del".to_string()),
            checked: false,
            destructive: true,
            enabled: true,
        },
    ]
}

/// Builds the compact toolbar overflow menu shown briefly during narrow sidebar transitions.
pub(crate) fn overflow_menu_entries(lang: Language, has_history: bool) -> Vec<GlassMenuEntry> {
    let t = calculator_strings_in(lang);
    vec![
        GlassMenuEntry::Item {
            id: CMD_OVERFLOW_HISTORY,
            label: t.menu_show_history.to_string(),
            icon: GlassMenuIcon::None,
            shortcut_text: Some("Ctrl+H".to_string()),
            checked: false,
            destructive: false,
            enabled: true,
        },
        GlassMenuEntry::Item {
            id: CMD_OVERFLOW_CLEAR_ALL,
            label: t.history_clear_all.to_string(),
            icon: GlassMenuIcon::Trash,
            shortcut_text: None,
            checked: false,
            destructive: true,
            enabled: has_history,
        },
    ]
}

/// Opens a CPU `tidal-glass` popup menu (`PanelPresenter::Layered`, zero D3D11).
pub(crate) fn open_calc_menu(
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    entries: &[GlassMenuEntry],
) -> Option<u32> {
    show_glass_menu(
        anchor,
        monitor_rect,
        AnchorPlacement::Below,
        theme,
        dpi_scale,
        entries,
        GlassBackdropContext::default(),
    )
}
