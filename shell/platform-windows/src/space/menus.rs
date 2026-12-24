//! What Mako Space says to the menu bar.

use shell_core::app_menus::{AppMenu, AppMenuRow};
use shell_core::i18n::{app_menu_strings, ui_strings};

use super::*;

impl SpaceApp {
    pub(super) fn app_menus(&mut self) -> Vec<AppMenu> {
        let lang = self.appearance.menu_bar.language.resolve(self.system_lang);
        let (s, ui, t) = (space_strings(lang), ui_strings(lang), app_menu_strings(lang));
        let listed = matches!(self.nav.current_route(), SpaceViewRoute::List);
        let actions = &mut self.menu_actions;
        let view = LaunchFilter::ALL
            .into_iter()
            .map(|filter| {
                let label = match filter {
                    LaunchFilter::All => s.filter_all,
                    LaunchFilter::Confirmed => s.filter_confirmed,
                    LaunchFilter::Reusable => s.filter_reusable,
                };
                actions
                    .row(label, &Control::Filter(filter))
                    .checked_if(self.filter == filter)
                    .enabled_if(listed)
            })
            .collect();
        let go = vec![
            AppMenuRow::on_keys(t.back, "Alt+Left").enabled_if(self.nav.can_go_back()),
            AppMenuRow::on_keys(t.forward, "Alt+Right").enabled_if(self.nav.can_go_forward()),
            AppMenuRow::Separator,
            actions.row(s.nav_launches, &Control::SidebarLaunches),
        ];
        vec![
            AppMenu::new(ui.menu_file, vec![AppMenuRow::on_keys(ui.close_window, "Alt+F4")]),
            AppMenu::new(ui.menu_edit, vec![AppMenuRow::on_keys(ui.find, "Ctrl+F")]),
            AppMenu::new(ui.menu_view, view),
            AppMenu::new(ui.menu_go, go),
        ]
    }
}
