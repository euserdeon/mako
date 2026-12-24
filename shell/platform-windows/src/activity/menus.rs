//! What the Activity Monitor says to the menu bar.

use shell_core::app_menus::{AppMenu, AppMenuRow, text_rows};
use shell_core::i18n::ui_strings;

use super::layout::MenuAction;
use super::*;

impl ActivityApp {
    pub(super) fn app_menus(&mut self) -> Vec<AppMenu> {
        let (s, ui) = (self.strings(), ui_strings(self.lang));
        // A question or the inspector over the window has the keyboard.
        let free = self.quit_dialog.is_none() && self.inspect_pid.is_none();
        let process = self.selected_process().filter(|_| free);
        let chosen = process.is_some();
        let has_path = process.is_some_and(|process| process.exe_path.is_some());
        let can_quit = process.is_some_and(|process| !process.is_kernel_pseudo());
        let actions = &mut self.menu_actions;

        let file = vec![
            actions.row(s.menu_inspect, &MenuAction::InspectSelected).shown_on("Ctrl+I").enabled_if(chosen),
            actions.row(s.menu_quit_process, &MenuAction::QuitSelected).shown_on("Del").enabled_if(can_quit),
            actions.row(s.menu_open_location, &MenuAction::RevealSelected).enabled_if(has_path),
            AppMenuRow::Separator,
            AppMenuRow::on_keys(ui.close_window, "Alt+F4"),
        ];

        // Ctrl+C is the text's while one types in the search, else the process's.
        let typing = free && self.search_focused;
        let mut edit = Vec::new();
        if typing {
            edit.extend(text_rows(ui, true));
        } else {
            edit.push(actions.row(s.menu_copy_pid, &MenuAction::CopyPid).shown_on("Ctrl+C").enabled_if(chosen));
        }
        edit.extend([
            actions.row(s.menu_copy_path, &MenuAction::CopyPath).enabled_if(has_path),
            AppMenuRow::Separator,
            AppMenuRow::on_keys(ui.find, "Ctrl+F").enabled_if(free),
        ]);

        let mut view: Vec<_> = ActivityTab::ALL
            .into_iter()
            .enumerate()
            .map(|(at, tab)| {
                AppMenuRow::on_keys(tab.label(s), &format!("Ctrl+{}", at + 1))
                    .checked_if(self.prefs.tab == tab)
                    .enabled_if(free)
            })
            .collect();
        view.push(AppMenuRow::Separator);
        view.extend(ProcessFilter::ALL.into_iter().map(|filter| {
            actions
                .row(filter.label(s), &MenuAction::SetFilter(filter))
                .checked_if(self.prefs.filter == filter)
                .enabled_if(free)
        }));
        if self.prefs.filter == ProcessFilter::Hierarchical {
            let closed = !self.collapsed_pids.is_empty();
            view.extend([
                AppMenuRow::Separator,
                actions.row(s.menu_expand_all, &MenuAction::ExpandAll).enabled_if(free && closed),
                actions.row(s.menu_collapse_all, &MenuAction::CollapseAll).enabled_if(free),
            ]);
        }
        let changed = !self.prefs.column_widths.is_empty() || !self.prefs.hidden_columns.is_empty();
        let often = RefreshInterval::ALL
            .into_iter()
            .map(|often| {
                actions
                    .row(often.label(s), &MenuAction::SetRefresh(often))
                    .checked_if(self.prefs.refresh == often)
            })
            .collect();
        view.extend([
            AppMenuRow::Separator,
            actions.row(s.menu_reset_columns, &MenuAction::ResetColumnWidths).enabled_if(free && changed),
            AppMenuRow::Submenu { label: s.menu_refresh_section.to_string(), rows: often },
            actions.row(s.menu_refresh_now, &MenuAction::RefreshNow).shown_on("Ctrl+R"),
        ]);

        vec![
            AppMenu::new(ui.menu_file, file),
            AppMenu::new(ui.menu_edit, edit),
            AppMenu::new(ui.menu_view, view),
        ]
    }
}
