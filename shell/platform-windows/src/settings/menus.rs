//! What Settings says to the menu bar: its panes, as macOS's own does.

use shell_core::app_menus::{AppMenu, AppMenuRow, text_rows};
use shell_core::i18n::{app_menu_strings, ui_strings};

use super::*;

impl SettingsApp {
    pub(super) fn app_menus(&mut self) -> Vec<AppMenu> {
        let lang = self.view.appearance.menu_bar.language.resolve(system_ui_language());
        let (ui, t) = (ui_strings(lang), app_menu_strings(lang));
        let mut edit = text_rows(ui, self.view.search.focused);
        edit.extend([
            AppMenuRow::Separator,
            // The search has no room in a narrow window.
            AppMenuRow::on_keys(ui.find, "Ctrl+F").enabled_if(!self.layout.compact),
        ]);
        let mut view = vec![
            AppMenuRow::on_keys(t.back, "Alt+Left").enabled_if(self.history.can(NavButton::Back)),
            AppMenuRow::on_keys(t.forward, "Alt+Right").enabled_if(self.history.can(NavButton::Forward)),
            AppMenuRow::Separator,
        ];
        let strings = self.layout.strings;
        view.extend(layout::panes().map(|(page, label)| {
            self.menu_actions.row(label(strings), &page).checked_if(self.page == page)
        }));
        vec![AppMenu::new(ui.menu_edit, edit), AppMenu::new(ui.menu_view, view)]
    }
}
