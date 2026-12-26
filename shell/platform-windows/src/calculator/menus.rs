//! Mako Calculator glass popup menus (*One menu, Mako's*).
//!
//! Every command list (Mode picker, History item context menu, Overflow menu) routes through
//! [`show_glass_menu`] with [`GlassMenuEntry`] and [`GlassBackdropContext::default()`] so it
//! shares the Dock's `tidal-glass` material with zero D3D11 overhead.

use calc_core::CalcMode;
use shell_core::app_menus::{AppMenu, AppMenuRow};
use shell_core::converter::UnitCategory;
use shell_core::i18n::{calculator_strings_in, ui_strings};
use shell_core::{DockTheme, Language, ScreenRect};

use crate::app_menus::Actions;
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

pub(crate) const CMD_CONV_CAT_BASE: u32 = 100;
pub(crate) const CMD_CONV_REFRESH: u32 = 120;
pub(crate) const CMD_CONV_UNIT_BASE: u32 = 200;

/// Localized display name for each of the 15 Converter categories.
pub(crate) fn category_label(cat: UnitCategory, lang: Language) -> &'static str {
    let t = calculator_strings_in(lang);
    match cat {
        UnitCategory::Angle => t.cat_angle,
        UnitCategory::Area => t.cat_area,
        UnitCategory::Currency => t.cat_currency,
        UnitCategory::Data => t.cat_data,
        UnitCategory::Energy => t.cat_energy,
        UnitCategory::Force => t.cat_force,
        UnitCategory::Fuel => t.cat_fuel,
        UnitCategory::Length => t.cat_length,
        UnitCategory::Power => t.cat_power,
        UnitCategory::Pressure => t.cat_pressure,
        UnitCategory::Speed => t.cat_speed,
        UnitCategory::Temperature => t.cat_temperature,
        UnitCategory::Time => t.cat_time,
        UnitCategory::Volume => t.cat_volume,
        UnitCategory::Weight => t.cat_weight,
    }
}

/// Builds the glass menu listing all 15 Converter categories (plus Currency Refresh).
pub(crate) fn convert_category_entries(lang: Language, active: UnitCategory) -> Vec<GlassMenuEntry> {
    let t = calculator_strings_in(lang);
    let mut entries: Vec<GlassMenuEntry> = UnitCategory::ALL
        .iter()
        .map(|&cat| GlassMenuEntry::Item {
            id: CMD_CONV_CAT_BASE + u32::from(cat.index()),
            label: category_label(cat, lang).to_string(),
            icon: GlassMenuIcon::None,
            shortcut_text: None,
            checked: cat == active,
            destructive: false,
            enabled: true,
        })
        .collect();
    if active == UnitCategory::Currency {
        entries.push(GlassMenuEntry::Separator);
        entries.push(GlassMenuEntry::Item {
            id: CMD_CONV_REFRESH,
            label: t.currency_refresh.to_string(),
            icon: GlassMenuIcon::None,
            shortcut_text: None,
            checked: false,
            destructive: false,
            enabled: true,
        });
    }
    entries
}

/// Builds the scrollable glass menu listing every unit inside `cat` (up to 53 currencies).
pub(crate) fn convert_unit_entries(cat: UnitCategory, active_idx: usize) -> Vec<GlassMenuEntry> {
    cat.units()
        .iter()
        .enumerate()
        .map(|(i, spec)| {
            let label = if cat == UnitCategory::Currency {
                match spec.currency_prefix {
                    Some(p) => format!("{} ({})", spec.code, p.trim()),
                    None => spec.code.to_string(),
                }
            } else {
                spec.symbol.to_string()
            };
            GlassMenuEntry::Item {
                id: CMD_CONV_UNIT_BASE + i as u32,
                label,
                icon: GlassMenuIcon::None,
                shortcut_text: None,
                checked: i == active_idx,
                destructive: false,
                enabled: true,
            }
        })
        .collect()
}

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
            enabled: true,
        },
        GlassMenuEntry::Separator,
        GlassMenuEntry::Item {
            id: CMD_TOGGLE_CONVERT,
            label: t.mode_convert.to_string(),
            icon: GlassMenuIcon::None,
            shortcut_text: Some("Ctrl+Alt+C".to_string()),
            checked: convert_enabled,
            destructive: false,
            enabled: active_mode != CalcMode::Programmer,
        },
        GlassMenuEntry::Item {
            id: CMD_MATH_NOTES,
            label: t.mode_math_notes.to_string(),
            icon: GlassMenuIcon::File,
            shortcut_text: Some("Ctrl+Alt+M".to_string()),
            checked: false,
            destructive: false,
            enabled: true,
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
            enabled: true,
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

/// Deterministic command actions published to Mako's top Menu Bar (`Mako.AppMenu`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CalcMenuAction {
    ExportHistory,
    Close,
    Undo,
    Redo,
    CopyResult,
    CopyExpr,
    Paste,
    Clear,
    ClearAll,
    SetMode(CalcMode),
    ToggleConvert,
    OpenMathNotes,
    ToggleHistory,
    ToggleRpn,
    ToggleBinaryPanel,
    ToggleThousands,
    SetDecimalPlaces(Option<u8>),
    Minimize,
    ToggleAlwaysOnTop,
    ShowShortcuts,
    ShowAbout,
}

/// Snapshot of Calculator state used to build an up-to-date native `AppMenu`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CalcMenuState {
    pub(crate) lang: Language,
    pub(crate) mode: CalcMode,
    pub(crate) convert_enabled: bool,
    pub(crate) rpn_enabled: bool,
    pub(crate) prog_show_binary: bool,
    pub(crate) history_open: bool,
    pub(crate) has_history: bool,
    pub(crate) thousands_separator: bool,
    pub(crate) decimal_places: Option<u8>,
    pub(crate) always_on_top: bool,
    pub(crate) modal_open: bool,
}

/// Builds Calculator's full File / Edit / View / Window / Help menu tree for Mako's Menu Bar.
pub(crate) fn build_app_menus(
    actions: &mut Actions<CalcMenuAction>,
    state: CalcMenuState,
) -> Vec<AppMenu> {
    let t = calculator_strings_in(state.lang);
    let ui = ui_strings(state.lang);
    let free = !state.modal_open;

    let file = vec![
        actions
            .row(t.menu_export_history, &CalcMenuAction::ExportHistory)
            .enabled_if(free && state.has_history),
        AppMenuRow::Separator,
        actions
            .row(ui.close_window, &CalcMenuAction::Close)
            .shown_on("Ctrl+W"),
    ];

    let edit = vec![
        actions
            .row(ui.undo, &CalcMenuAction::Undo)
            .shown_on("Ctrl+Z")
            .enabled_if(free),
        actions
            .row(ui.redo, &CalcMenuAction::Redo)
            .shown_on("Ctrl+Shift+Z")
            .enabled_if(free),
        AppMenuRow::Separator,
        actions
            .row(t.menu_copy_result, &CalcMenuAction::CopyResult)
            .shown_on("Ctrl+C")
            .enabled_if(free),
        actions
            .row(t.menu_copy_expr, &CalcMenuAction::CopyExpr)
            .shown_on("Ctrl+Shift+C")
            .enabled_if(free),
        actions
            .row(ui.paste, &CalcMenuAction::Paste)
            .shown_on("Ctrl+V")
            .enabled_if(free),
        AppMenuRow::Separator,
        actions
            .row(t.menu_clear, &CalcMenuAction::Clear)
            .shown_on("Esc")
            .enabled_if(free),
        actions
            .row(t.menu_clear_all, &CalcMenuAction::ClearAll)
            .shown_on("Alt+Esc")
            .enabled_if(free),
    ];

    let mut decimal_rows = Vec::with_capacity(18);
    decimal_rows.push(
        actions
            .row(t.decimal_auto, &CalcMenuAction::SetDecimalPlaces(None))
            .checked_if(state.decimal_places.is_none())
            .enabled_if(free),
    );
    decimal_rows.push(AppMenuRow::Separator);
    for n in 0u8..=15 {
        let label = n.to_string();
        decimal_rows.push(
            actions
                .row(&label, &CalcMenuAction::SetDecimalPlaces(Some(n)))
                .checked_if(state.decimal_places == Some(n))
                .enabled_if(free),
        );
    }

    let view = vec![
        actions
            .row(t.mode_basic, &CalcMenuAction::SetMode(CalcMode::Basic))
            .shown_on("Ctrl+1")
            .checked_if(state.mode == CalcMode::Basic && !state.convert_enabled)
            .enabled_if(free),
        actions
            .row(
                t.mode_scientific,
                &CalcMenuAction::SetMode(CalcMode::Scientific),
            )
            .shown_on("Ctrl+2")
            .checked_if(state.mode == CalcMode::Scientific && !state.convert_enabled)
            .enabled_if(free),
        actions
            .row(
                t.mode_programmer,
                &CalcMenuAction::SetMode(CalcMode::Programmer),
            )
            .shown_on("Ctrl+3")
            .checked_if(state.mode == CalcMode::Programmer)
            .enabled_if(free),
        AppMenuRow::Separator,
        actions
            .row(t.mode_convert, &CalcMenuAction::ToggleConvert)
            .shown_on("Ctrl+Alt+C")
            .checked_if(state.convert_enabled)
            .enabled_if(free && state.mode != CalcMode::Programmer),
        actions
            .row(t.mode_math_notes, &CalcMenuAction::OpenMathNotes)
            .shown_on("Ctrl+Alt+M")
            .enabled_if(free),
        AppMenuRow::Separator,
        actions
            .row(t.menu_show_history, &CalcMenuAction::ToggleHistory)
            .shown_on("Ctrl+H")
            .checked_if(state.history_open)
            .enabled_if(free),
        actions
            .row(t.mode_rpn, &CalcMenuAction::ToggleRpn)
            .shown_on("Ctrl+R")
            .checked_if(state.rpn_enabled)
            .enabled_if(free && state.mode != CalcMode::Programmer && !state.convert_enabled),
        actions
            .row(t.prog_show_binary, &CalcMenuAction::ToggleBinaryPanel)
            .shown_on("Ctrl+B")
            .checked_if(state.prog_show_binary)
            .enabled_if(free && state.mode == CalcMode::Programmer),
        AppMenuRow::Separator,
        actions
            .row(t.menu_thousands, &CalcMenuAction::ToggleThousands)
            .checked_if(state.thousands_separator)
            .enabled_if(free),
        AppMenuRow::Submenu {
            label: t.menu_decimal_places.to_string(),
            rows: decimal_rows,
        },
    ];

    let window = vec![
        actions
            .row(ui.minimize, &CalcMenuAction::Minimize)
            .shown_on("Ctrl+M")
            .enabled_if(free),
        actions
            .row(t.menu_always_on_top, &CalcMenuAction::ToggleAlwaysOnTop)
            .shown_on("Ctrl+T")
            .checked_if(state.always_on_top)
            .enabled_if(free),
    ];

    let help = vec![
        actions
            .row(t.menu_shortcuts, &CalcMenuAction::ShowShortcuts)
            .enabled_if(free),
        actions
            .row(t.about_calc, &CalcMenuAction::ShowAbout)
            .enabled_if(free),
    ];

    vec![
        AppMenu::new(ui.menu_file, file),
        AppMenu::new(ui.menu_edit, edit),
        AppMenu::new(ui.menu_view, view),
        AppMenu::new(ui.menu_window, window),
        AppMenu::new(ui.menu_help, help),
    ]
}

/// Localized rows shown in the glass Keyboard Shortcuts info card.
pub(crate) fn shortcut_card_lines(lang: Language) -> Vec<(String, String)> {
    let t = calculator_strings_in(lang);
    let ui = ui_strings(lang);
    vec![
        (t.mode_basic.to_string(), "Ctrl+1".to_string()),
        (t.mode_scientific.to_string(), "Ctrl+2".to_string()),
        (t.mode_programmer.to_string(), "Ctrl+3".to_string()),
        (t.shortcut_convert.to_string(), "Ctrl+Alt+C".to_string()),
        (t.shortcut_math_notes.to_string(), "Ctrl+Alt+M".to_string()),
        (t.shortcut_history.to_string(), "Ctrl+H".to_string()),
        (t.shortcut_rpn.to_string(), "Ctrl+R".to_string()),
        (t.shortcut_binary.to_string(), "Ctrl+B".to_string()),
        (t.menu_copy_result.to_string(), "Ctrl+C".to_string()),
        (t.menu_copy_expr.to_string(), "Ctrl+Shift+C".to_string()),
        (ui.paste.to_string(), "Ctrl+V".to_string()),
        (ui.undo.to_string(), "Ctrl+Z".to_string()),
        (t.tip_second.to_string(), "Shift".to_string()),
        (t.tip_sqrt.to_string(), "Alt+V".to_string()),
        (t.shortcut_always_on_top.to_string(), "Ctrl+T".to_string()),
        (t.menu_clear.to_string(), "Esc".to_string()),
        (t.shortcut_clear_all.to_string(), "Alt+Esc".to_string()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_menus::testing;

    #[test]
    fn app_menus_pass_soundness_and_reflect_state_in_all_6_languages() {
        for lang in Language::ALL {
            let mut actions = Actions::default();
            let menus = build_app_menus(
                &mut actions,
                CalcMenuState {
                    lang,
                    mode: CalcMode::Scientific,
                    convert_enabled: false,
                    rpn_enabled: true,
                    prog_show_binary: false,
                    history_open: true,
                    has_history: true,
                    thousands_separator: true,
                    decimal_places: Some(4),
                    always_on_top: true,
                    modal_open: false,
                },
            );
            assert_eq!(menus.len(), 5);
            testing::assert_sound(&menus);

            let t = calculator_strings_in(lang);
            assert!(testing::is_on(&menus, t.mode_scientific));
            assert!(!testing::is_on(&menus, t.mode_basic));
            assert!(testing::can(&menus, t.mode_programmer));
            assert!(!testing::can(&menus, t.prog_show_binary));
            assert!(testing::can(&menus, t.mode_convert));
            assert!(testing::can(&menus, t.mode_math_notes));
            assert!(testing::is_on(&menus, t.menu_show_history));
            assert!(testing::is_on(&menus, t.mode_rpn));
            assert!(testing::is_on(&menus, t.menu_thousands));
            assert!(testing::is_on(&menus, t.menu_always_on_top));
            assert!(testing::is_on(&menus, "4"));
            assert!(!testing::is_on(&menus, t.decimal_auto));

            let cmd_id = testing::command(&menus, t.mode_rpn);
            assert_eq!(actions.get(cmd_id), Some(CalcMenuAction::ToggleRpn));
            let dec_id = testing::command(&menus, "4");
            assert_eq!(actions.get(dec_id), Some(CalcMenuAction::SetDecimalPlaces(Some(4))));
        }
    }

    #[test]
    fn app_menus_disable_interactive_rows_when_modal_is_open() {
        let mut actions = Actions::default();
        let menus = build_app_menus(
            &mut actions,
            CalcMenuState {
                lang: Language::EnUs,
                mode: CalcMode::Basic,
                convert_enabled: false,
                rpn_enabled: false,
                prog_show_binary: false,
                history_open: false,
                has_history: false,
                thousands_separator: false,
                decimal_places: None,
                always_on_top: false,
                modal_open: true,
            },
        );
        let t = calculator_strings_in(Language::EnUs);
        assert!(!testing::can(&menus, t.menu_export_history));
        assert!(!testing::can(&menus, t.mode_scientific));
        assert!(!testing::can(&menus, t.mode_rpn));
        assert!(!testing::can(&menus, t.menu_show_history));
        assert!(!testing::can(&menus, t.menu_shortcuts));
        assert!(testing::is_on(&menus, t.decimal_auto));
    }

    #[test]
    fn glass_mode_menu_reflects_rpn_checkmark() {
        let entries = mode_menu_entries(Language::PtBr, CalcMode::Scientific, false, true);
        let sci = entries
            .iter()
            .find_map(|e| match e {
                GlassMenuEntry::Item { id: CMD_MODE_SCIENTIFIC, checked, enabled, .. } => {
                    Some((*checked, *enabled))
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(sci, (true, true));
        let rpn = entries
            .iter()
            .find_map(|e| match e {
                GlassMenuEntry::Item { id: CMD_TOGGLE_RPN, checked, enabled, .. } => {
                    Some((*checked, *enabled))
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(rpn, (true, true));
    }
}
