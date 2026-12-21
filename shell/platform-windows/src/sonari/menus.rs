//! Sonari's menus, as Safari has them: a tab's, the page menu at the start of the Smart Search
//! field, Share, New Tab's, the sidebar's rows and the settings' pop-ups. They are Mako's glass
//! menus; what is chosen comes back as an [`Action`].

use super::web::PageMenuItem;
use shell_core::i18n::fill;
use shell_core::sonari::Tab;
use shell_core::{SonariStrings, sonari::is_own_page};
use shell_ui::{AnchorPlacement, GlassMenuEntry, GlassMenuIcon};


/// What a menu item does.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Action {
    NewTab,
    NewWindow,
    NewPrivateWindow,
    ReopenTab,
    Reload(u64),
    Duplicate(u64),
    Pin(u64, bool),
    Mute(u64, bool),
    CopyLink(u64),
    CloseTab(u64),
    CloseOthers(u64),
    CloseRight(u64),
    ShowAllTabs,
    ShowDownloads,
    ZoomIn,
    ZoomOut,
    ActualSize,
    Find,
    Print,
    SaveAs,
    WebInspector,
    Settings,
    SiteSettings,
    ToggleSidebar,
    ToggleFavoritesBar,
    ToggleStatusBar,
    ClearHistory,
    /// Clear the history from a time on (seconds since 1970).
    ClearHistorySince(i64),
    /// What is behind the Start Page; a picture of one's own; soft or sharp; the monitor.
    StartBackground(shell_core::sonari::settings::StartBackground),
    StartPicture,
    StartSoft,
    StartMonitor,
    ToggleFavorite,
    AddToReadingList,
    EmailLink,
    Open { url: String, new_tab: bool },
    DeleteFavorite(usize),
    RemoveReading(usize),
    MarkRead(usize),
    RemoveVisit(String),
    /// An item of the page's own context menu.
    PageCommand(i32),
}

/// A menu waiting to be shown once the window is free (outside the message being handled).
pub(super) struct PendingMenu {
    pub anchor: (f32, f32),
    pub placement: AnchorPlacement,
    pub entries: Vec<GlassMenuEntry>,
    pub actions: Vec<(u32, Action)>,
}

impl PendingMenu {
    pub(super) fn resolve(&self, id: u32) -> Option<Action> {
        self.actions
            .iter()
            .find(|(n, _)| *n == id)
            .map(|(_, a)| a.clone())
    }
}

#[derive(Default)]
pub(super) struct Builder {
    next: u32,
    pub actions: Vec<(u32, Action)>,
    pub entries: Vec<GlassMenuEntry>,
}

impl Builder {
    pub(super) fn item(&mut self, label: &str, icon: GlassMenuIcon, shortcut: Option<&str>, action: Action) -> &mut Self {
        self.item_with(label, icon, shortcut, action, false, true)
    }

    pub(super) fn item_with(
        &mut self,
        label: &str,
        icon: GlassMenuIcon,
        shortcut: Option<&str>,
        action: Action,
        checked: bool,
        enabled: bool,
    ) -> &mut Self {
        self.next += 1;
        self.actions.push((self.next, action));
        self.entries.push(GlassMenuEntry::Item {
            id: self.next,
            label: label.to_string(),
            icon,
            shortcut_text: shortcut.map(str::to_string),
            checked,
            destructive: false,
            enabled,
        });
        self
    }

    /// A submenu made by `fill`; nothing when it adds no items.
    pub(super) fn submenu(&mut self, label: &str, fill: impl FnOnce(&mut Self)) -> &mut Self {
        let outer = std::mem::take(&mut self.entries);
        fill(self);
        let items = std::mem::replace(&mut self.entries, outer);
        if !items.is_empty() {
            self.entries.push(GlassMenuEntry::Submenu {
                label: label.to_string(),
                icon: GlassMenuIcon::None,
                items,
            });
        }
        self
    }

    pub(super) fn separator(&mut self) -> &mut Self {
        if !matches!(self.entries.last(), None | Some(GlassMenuEntry::Separator)) {
            self.entries.push(GlassMenuEntry::Separator);
        }
        self
    }

    pub(super) fn pending(self, anchor: (f32, f32), placement: AnchorPlacement) -> PendingMenu {
        PendingMenu {
            anchor,
            placement,
            entries: self.entries,
            actions: self.actions,
        }
    }
}

/// A tab's menu (a right click on it).
/// Clear History's choices, as Safari offers them: the last hour, today, today and yesterday, or
/// all of it. `now` and where the user's day began are in seconds since 1970.
pub(super) fn clear_history_menu(t: &SonariStrings, now: i64, today_began: i64) -> Builder {
    let mut b = Builder::default();
    b.item(t.history_clear_hour, GlassMenuIcon::None, None, Action::ClearHistorySince(now - 3600))
        .item(t.history_today, GlassMenuIcon::None, None, Action::ClearHistorySince(today_began))
        .item(t.history_clear_two_days, GlassMenuIcon::None, None, Action::ClearHistorySince(today_began - 86_400))
        .separator()
        .item(t.history_clear_all, GlassMenuIcon::Trash, None, Action::ClearHistory);
    b
}

pub(super) fn tab_menu(t: &SonariStrings, tab: &Tab, has_others: bool, has_right: bool) -> Builder {
    let mut b = Builder::default();
    let id = tab.id;
    b.item(t.menu_new_tab, GlassMenuIcon::NewTab, Some("Ctrl+T"), Action::NewTab)
        .separator()
        .item(t.menu_reload, GlassMenuIcon::Refresh, Some("Ctrl+R"), Action::Reload(id))
        .item(t.menu_duplicate, GlassMenuIcon::NewTab, None, Action::Duplicate(id));
    if tab.pinned {
        b.item(t.menu_unpin, GlassMenuIcon::Unpin, None, Action::Pin(id, false));
    } else {
        b.item(t.menu_pin, GlassMenuIcon::Pin, None, Action::Pin(id, true));
    }
    if tab.playing_audio || tab.muted {
        let label = if tab.muted { t.menu_unmute } else { t.menu_mute };
        b.item(label, GlassMenuIcon::None, None, Action::Mute(id, !tab.muted));
    }
    b.item_with(t.menu_copy_link, GlassMenuIcon::Copy, None, Action::CopyLink(id), false, !is_own_page(&tab.url))
        .separator()
        .item(t.menu_close_tab, GlassMenuIcon::Close, Some("Ctrl+W"), Action::CloseTab(id))
        .item_with(t.menu_close_others, GlassMenuIcon::None, None, Action::CloseOthers(id), false, has_others)
        .item_with(t.menu_close_right, GlassMenuIcon::None, None, Action::CloseRight(id), false, has_right)
        .separator()
        .item(t.menu_show_all_tabs, GlassMenuIcon::ViewIcons, Some("Ctrl+Shift+\\"), Action::ShowAllTabs);
    b
}

/// The page menu at the start of the Smart Search field.
#[allow(clippy::too_many_arguments)]
pub(super) fn page_menu(
    t: &SonariStrings,
    zoom: f64,
    site: Option<&str>,
    real_page: bool,
    develop: bool,
    sidebar: bool,
    favorites_bar: bool,
    status_bar: bool,
    favorite: bool,
) -> Builder {
    let mut b = Builder::default();
    let percent = (zoom * 100.0).round() as i32;
    b.item_with(&fill(t.menu_zoom_level, &[&percent]), GlassMenuIcon::None, None, Action::ActualSize, false, false)
        .item_with(t.menu_zoom_in, GlassMenuIcon::None, Some("Ctrl++"), Action::ZoomIn, false, real_page)
        .item_with(t.menu_zoom_out, GlassMenuIcon::None, Some("Ctrl+-"), Action::ZoomOut, false, real_page)
        .item_with(t.menu_actual_size, GlassMenuIcon::None, Some("Ctrl+0"), Action::ActualSize, false, real_page && (zoom - 1.0).abs() > 0.001)
        .separator()
        .item_with(t.menu_find, GlassMenuIcon::Search, Some("Ctrl+F"), Action::Find, false, real_page)
        .item_with(t.menu_print, GlassMenuIcon::None, Some("Ctrl+P"), Action::Print, false, real_page)
        .item_with(t.menu_save_as, GlassMenuIcon::Downloads, Some("Ctrl+S"), Action::SaveAs, false, real_page)
        .separator()
        .item_with(
            if favorite { t.menu_remove_favorite } else { t.menu_add_favorite },
            GlassMenuIcon::Tag,
            Some("Ctrl+D"),
            Action::ToggleFavorite,
            false,
            real_page,
        )
        .item_with(t.menu_add_reading_list, GlassMenuIcon::None, Some("Ctrl+Shift+D"), Action::AddToReadingList, false, real_page);
    if let Some(site) = site {
        b.separator().item(&fill(t.menu_site_settings, &[&site]), GlassMenuIcon::Settings, None, Action::SiteSettings);
    }
    if develop {
        b.item_with(t.menu_web_inspector, GlassMenuIcon::Terminal, Some("Ctrl+Shift+I"), Action::WebInspector, false, real_page);
    }
    b.separator()
        .item(if sidebar { t.menu_hide_sidebar } else { t.menu_show_sidebar }, GlassMenuIcon::None, Some("Ctrl+Shift+L"), Action::ToggleSidebar)
        .item(if favorites_bar { t.menu_hide_favorites_bar } else { t.menu_show_favorites_bar }, GlassMenuIcon::None, Some("Ctrl+Shift+B"), Action::ToggleFavoritesBar)
        .item(if status_bar { t.menu_hide_status_bar } else { t.menu_show_status_bar }, GlassMenuIcon::None, Some("Ctrl+/"), Action::ToggleStatusBar)
        .separator()
        .item(t.menu_show_downloads, GlassMenuIcon::Downloads, Some("Ctrl+J"), Action::ShowDownloads)
        .item(t.menu_clear_history, GlassMenuIcon::Trash, None, Action::ClearHistory)
        .item(t.menu_settings, GlassMenuIcon::Settings, Some("Ctrl+,"), Action::Settings);
    b
}

/// The page's context menu, as the engine offers it, in Sonari's glass.
pub(super) fn page_context_menu(items: &[PageMenuItem]) -> Builder {
    let mut b = Builder::default();
    fill_page_items(&mut b, items);
    while matches!(b.entries.last(), Some(GlassMenuEntry::Separator)) {
        b.entries.pop();
    }
    b
}

fn fill_page_items(b: &mut Builder, items: &[PageMenuItem]) {
    for item in items {
        if item.separator {
            b.separator();
        } else if !item.children.is_empty() {
            b.submenu(&item.label, |b| fill_page_items(b, &item.children));
        } else if !item.label.is_empty() {
            let shortcut = (!item.shortcut.is_empty()).then_some(item.shortcut.as_str());
            b.item_with(&item.label, GlassMenuIcon::None, shortcut, Action::PageCommand(item.command), item.checked, item.enabled);
        }
    }
}

/// The Share button's menu.
pub(super) fn share_menu(t: &SonariStrings, favorite: bool, in_reading_list: bool) -> Builder {
    let mut b = Builder::default();
    let fav = if favorite { t.menu_remove_favorite } else { t.menu_add_favorite };
    b.item(fav, GlassMenuIcon::Tag, Some("Ctrl+D"), Action::ToggleFavorite)
        .item_with(t.menu_add_reading_list, GlassMenuIcon::None, Some("Ctrl+Shift+D"), Action::AddToReadingList, false, !in_reading_list)
        .separator()
        .item(t.menu_copy_link, GlassMenuIcon::Copy, None, Action::CopyLink(0))
        .item(t.menu_email_link, GlassMenuIcon::None, None, Action::EmailLink);
    b
}

/// New Tab's menu (a right click on +).
pub(super) fn new_menu(t: &SonariStrings, can_reopen: bool) -> Builder {
    let mut b = Builder::default();
    b.item(t.menu_new_tab, GlassMenuIcon::NewTab, Some("Ctrl+T"), Action::NewTab)
        .item(t.menu_new_window, GlassMenuIcon::None, Some("Ctrl+N"), Action::NewWindow)
        .item(t.menu_new_private_window, GlassMenuIcon::Lock, Some("Ctrl+Shift+N"), Action::NewPrivateWindow)
        .separator()
        .item_with(t.menu_reopen_tab, GlassMenuIcon::Undo, Some("Ctrl+Shift+T"), Action::ReopenTab, false, can_reopen);
    b
}

/// What can be done to a row of the sidebar or the Start Page.
pub(super) enum RowKind {
    Favorite(usize),
    Reading(usize),
    History,
    Other,
}

pub(super) fn row_menu(t: &SonariStrings, url: &str, kind: RowKind) -> Builder {
    let mut b = Builder::default();
    b.item(t.menu_open, GlassMenuIcon::Open, None, Action::Open { url: url.to_string(), new_tab: false })
        .item(t.menu_open_new_tab, GlassMenuIcon::NewTab, None, Action::Open { url: url.to_string(), new_tab: true })
        .separator();
    match kind {
        RowKind::Favorite(n) => {
            b.item(t.menu_delete, GlassMenuIcon::Trash, None, Action::DeleteFavorite(n));
        }
        RowKind::Reading(n) => {
            b.item(t.menu_mark_read, GlassMenuIcon::None, None, Action::MarkRead(n))
                .item(t.menu_remove, GlassMenuIcon::Trash, None, Action::RemoveReading(n));
        }
        RowKind::History => {
            b.item(t.menu_delete, GlassMenuIcon::Trash, None, Action::RemoveVisit(url.to_string()));
        }
        RowKind::Other => {}
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::Language;
    use shell_core::i18n::sonari_strings_in;
    use shell_core::sonari::Tabs;

    #[test]
    fn a_tab_menu_offers_what_the_tab_can_do() {
        let t = sonari_strings_in(Language::EnUs);
        let mut tabs = Tabs::new();
        let id = tabs.open("https://a.com", true);
        let tab = tabs.get(id).unwrap();
        let menu = tab_menu(t, tab, false, false).pending((0.0, 0.0), AnchorPlacement::Cursor);
        let labels: Vec<&str> = menu
            .entries
            .iter()
            .filter_map(|e| match e {
                GlassMenuEntry::Item { label, .. } => Some(label.as_str()),
                _ => None,
            })
            .collect();
        assert!(labels.contains(&t.menu_pin));
        assert!(!labels.contains(&t.menu_mute), "no sound, nothing to mute");
        let close = menu.actions.iter().find(|(_, a)| *a == Action::CloseTab(id)).unwrap().0;
        assert_eq!(menu.resolve(close), Some(Action::CloseTab(id)));
        assert_eq!(menu.resolve(999), None);
        assert!(
            !matches!(menu.entries.first(), Some(GlassMenuEntry::Separator)),
            "no separator first"
        );
    }

}
