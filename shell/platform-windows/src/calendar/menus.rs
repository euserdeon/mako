//! What the Calendar says to the menu bar.

use shell_core::app_menus::{AppMenu, AppMenuRow, text_rows};
use shell_core::i18n::{app_menu_strings, ui_strings};

use super::*;

/// What its menus do that no key of it does.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum MenuAction {
    NewAllDayEvent,
    Today,
    Show(Section),
    ShowCalendar(ItemId),
}

impl CalendarApp {
    pub(super) fn app_menus(&mut self) -> Vec<AppMenu> {
        let (s, ui, t) = (self.strings, ui_strings(self.lang), app_menu_strings(self.lang));
        // An editor, a list or the picker of cities over the window has the keyboard.
        let typing = self.editor.is_some() || self.alarm_editor.is_some() || self.picker.is_some();
        let free = !typing && self.popup.is_none();
        let days = self.section == Section::Calendar;
        let actions = &mut self.menu_actions;

        let mut file = Vec::new();
        let new = match self.section {
            Section::Calendar => Some(s.new_event),
            Section::Alarms => Some(s.new_alarm),
            Section::Timer => Some(s.new_timer),
            Section::WorldClock => Some(s.add_city),
            Section::Stopwatch => None,
        };
        file.extend(new.map(|label| AppMenuRow::on_keys(label, "Ctrl+N").enabled_if(free)));
        if days {
            let label = format!("{} ({})", s.new_event, s.all_day_short);
            file.push(actions.row(&label, &MenuAction::NewAllDayEvent).enabled_if(free));
        }
        file.extend([AppMenuRow::Separator, AppMenuRow::on_keys(ui.close_window, "Alt+F4")]);

        let mut view: Vec<_> = Section::ALL
            .into_iter()
            .zip(s.sections)
            .filter(|&(section, _)| section_ready(section))
            .map(|(section, label)| {
                actions.row(label, &MenuAction::Show(section)).checked_if(self.section == section)
            })
            .collect();
        view.push(AppMenuRow::Separator);
        view.extend(VIEWS.into_iter().zip(s.views).enumerate().map(|(at, (view, label))| {
            AppMenuRow::on_keys(label, &format!("Ctrl+{}", at + 1))
                .checked_if(days && self.state.view == view)
                .enabled_if(free && days)
        }));
        view.extend([
            AppMenuRow::Separator,
            actions.row(s.today, &MenuAction::Today).shown_on("T").enabled_if(free && days),
            AppMenuRow::on_keys(t.previous, "Ctrl+Left").enabled_if(free && days),
            AppMenuRow::on_keys(t.next, "Ctrl+Right").enabled_if(free && days),
        ]);
        let calendars = self
            .data
            .calendars
            .iter()
            .map(|calendar| {
                actions
                    .row(&calendar.name, &MenuAction::ShowCalendar(calendar.id))
                    .checked_if(calendar.visible)
                    .enabled_if(free && days)
            })
            .collect();
        view.extend([
            AppMenuRow::Separator,
            AppMenuRow::Submenu { label: s.calendars.to_string(), rows: calendars },
        ]);

        vec![
            AppMenu::new(ui.menu_file, file),
            AppMenu::new(ui.menu_edit, text_rows(ui, typing)),
            AppMenu::new(ui.menu_view, view),
        ]
    }

    pub(super) fn run_menu_action(&mut self, action: MenuAction) {
        match action {
            MenuAction::NewAllDayEvent => self.new_all_day_event(self.state.selected),
            MenuAction::Today => self.go_today(),
            MenuAction::Show(section) => self.show_section(section),
            MenuAction::ShowCalendar(id) => self.toggle_calendar(id),
        }
    }
}
