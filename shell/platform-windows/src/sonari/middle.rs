//! The middle button (a press of the wheel), everywhere in Sonari but on a page, where it is the
//! page's: what opens somewhere opens in a new tab, and what is a tab closes, as in every
//! browser. Shift brings the new tab forward.

use serde_json::Value;

use super::layout::Hit;
use super::pages::{PageHit, SideRow};
use super::{Damage, SonariApp};
use crate::app_window::{MakoAppWindow, WinModifiers};

/// The address one step back (or `forward`) in what DevTools' `Page.getNavigationHistory` says.
pub(super) fn step_address(answer: &str, forward: bool) -> Option<String> {
    let json: Value = serde_json::from_str(answer).ok()?;
    let now = usize::try_from(json.get("currentIndex")?.as_u64()?).ok()?;
    let at = if forward { now.checked_add(1)? } else { now.checked_sub(1)? };
    let url = json.get("entries")?.get(at)?.get("url")?.as_str()?;
    (!url.is_empty()).then(|| url.to_string())
}

impl SonariApp {
    pub(super) fn middle_press(&mut self, window: &mut MakoAppWindow, x: f32, y: f32, mods: WinModifiers) {
        let front = self.settings().new_tab_comes_forward != mods.shift;
        // What lies over the page keeps the press from what is under it.
        if self.forms.panel_at(x, y) || self.front_sheet().is_some() && self.layout.page.contains(x, y) {
            return;
        }
        if self.middle_on_card(window, x, y) || self.favorites_menu_middle(window, x, y, front) {
            return;
        }
        if let Some(list) = self.list.as_ref().filter(|l| l.panel.contains(x, y)) {
            if let Some(url) = list.row_at(x, y).and_then(|n| self.line_url(n)) {
                self.open_beside(window, &url, front);
            }
            return;
        }
        if self.is_covered(x, y) {
            return;
        }
        if let Some(hit) = self.chrome_at(x, y) {
            self.middle_on_chrome(window, hit, front);
            return;
        }
        if let Some(hit) = self.page_hit_at(x, y).0 {
            self.middle_on_page(window, hit, front);
        }
    }

    /// Opens `url` in a new tab, behind this one unless it is to come to the `front`.
    pub(super) fn open_beside(&mut self, window: &mut MakoAppWindow, url: &str, front: bool) {
        self.library.mark_read(url);
        self.library_dirty = true;
        self.open_tab(window, url, front);
        if front {
            self.focus_page(window);
        }
        self.damage.mark(Damage::Full);
    }

    fn close_tab_at(&mut self, window: &mut MakoAppWindow, n: usize) {
        if let Some(id) = self.tabs.all().get(n).map(|tab| tab.id) {
            self.keep_widths(n);
            self.close_tab(window, id);
            self.follow_pointer();
        }
    }

    /// On a drop's open card, a row's tab closes. True when it was on the card.
    fn middle_on_card(&mut self, window: &mut MakoAppWindow, x: f32, y: f32) -> bool {
        let Some(card) = self.card.filter(|c| c.open) else {
            return false;
        };
        let Some(geom) = self.card_geom.as_ref().filter(|g| g.panel.contains(x, y)) else {
            return false;
        };
        let row = geom.rows.iter().position(|r| r.contains(x, y)).unwrap_or(0);
        if let Some(&id) = self.card_tabs(card.tab).get(row) {
            self.close_card();
            self.close_tab(window, id);
        }
        true
    }

    fn middle_on_chrome(&mut self, window: &mut MakoAppWindow, hit: Hit, front: bool) {
        match hit {
            Hit::Tab(n) | Hit::TabClose(n) | Hit::TabAudio(n) => self.close_tab_at(window, n),
            // In Compact the address is the tab in front.
            Hit::Address if self.compact() && !self.field_focused => self.close_tab_at(window, self.layout.front),
            Hit::Favorite(n) => {
                if let Some(id) = self.library.favorites.get(n).map(|b| b.id) {
                    self.open_favorite_beside(window, id, front);
                }
            }
            Hit::Favorites | Hit::FavoritesMore => self.open_beside(window, shell_core::sonari::FAVORITES_URL, front),
            Hit::Downloads => self.open_beside(window, shell_core::sonari::DOWNLOADS_URL, front),
            // The page before, or after, in a tab of its own: this one stays where it is.
            Hit::Back | Hit::Forward => {
                let forward = hit == Hit::Forward;
                if let Some(id) = self.tabs.active().filter(|t| if forward { t.can_forward } else { t.can_back }).map(|t| t.id) {
                    self.web.ask_step(id, forward, front);
                }
            }
            Hit::Reload => {
                if let Some(url) = self.tabs.active().map(|t| t.url.clone()) {
                    self.open_beside(window, &url, front);
                }
            }
            Hit::NewTab => self.new_tab(window),
            Hit::Home => {
                let url = self.settings().new_page_url(shell_core::sonari::settings::NewPage::Homepage, None);
                self.open_beside(window, &url, front);
            }
            Hit::Sidebar | Hit::TabGroups | Hit::AddGroup | Hit::PageMenu | Hit::Privacy | Hit::Address | Hit::Sound | Hit::Translate | Hit::Share | Hit::Extension(_) | Hit::MoreExtensions | Hit::Overview | Hit::MoreTabs | Hit::AppMenu => {}
        }
    }

    fn middle_on_page(&mut self, window: &mut MakoAppWindow, hit: PageHit, front: bool) {
        match hit {
            PageHit::Start(section, n) => {
                let Some(entry) = self.start_data().entry(section, n).cloned() else {
                    return;
                };
                if entry.folder.is_some() {
                    self.open_favorite_beside(window, entry.favorite, front);
                } else {
                    if section == super::pages::Section::Closed {
                        self.tabs.forget_closed(&entry.url);
                    }
                    self.open_beside(window, &entry.url, front);
                }
            }
            // Closing from the overview keeps the overview.
            PageHit::OverviewTab(n) | PageHit::OverviewClose(n) => self.activate_page(window, PageHit::OverviewClose(n)),
            PageHit::OverviewNew => self.new_tab(window),
            PageHit::StartSettings => self.open_settings(window, super::prefs::Pane::Appearance),
            PageHit::Side(n) | PageHit::SideMore(n) | PageHit::SideOpen(n) | PageHit::SideClose(n) | PageHit::SideSound(n) => match self.sidebar_lines().get(n).map(|l| l.row) {
                Some(row @ (SideRow::Tab { .. } | SideRow::Set(_))) => self.middle_on_group_line(window, row, front),
                Some(SideRow::Item(list, n)) => {
                    if let Some(url) = self.side_url(list, n) {
                        self.open_beside(window, &url, front);
                    }
                }
                Some(SideRow::Favorite(id)) => self.open_favorite_beside(window, id, front),
                Some(SideRow::AllFavorites) => self.open_beside(window, shell_core::sonari::FAVORITES_URL, front),
                Some(SideRow::AllHistory) => self.open_beside(window, shell_core::sonari::HISTORY_URL, front),
                Some(SideRow::Header | SideRow::Nothing | SideRow::Saved(_) | SideRow::ClearHistory) | None => {}
            },
            PageHit::History(item) => {
                if let Some(url) = self.history_line_url(item) {
                    self.open_beside(window, &url, front);
                }
            }
            PageHit::Favorites(item) => self.favorites_page_middle(window, item, front),
            PageHit::Widget(id, part) => {
                if let Some(entry) = self.widget_entry(id, part) {
                    self.open_beside(window, &entry.url, front);
                }
            }
            PageHit::StartPage(_) | PageHit::Download(_) | PageHit::StartSearch | PageHit::StartCustomize | PageHit::StartAddShortcut | PageHit::Retry | PageHit::Unlock => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_before_and_the_one_after_are_read_from_the_engines_history() {
        let said = r#"{"currentIndex":1,"entries":[
            {"id":1,"url":"https://a.com/","title":"A"},
            {"id":2,"url":"https://b.com/","title":"B"},
            {"id":3,"url":"https://c.com/","title":"C"}]}"#;
        assert_eq!(step_address(said, false).as_deref(), Some("https://a.com/"));
        assert_eq!(step_address(said, true).as_deref(), Some("https://c.com/"));
        let first = r#"{"currentIndex":0,"entries":[{"url":"https://a.com/"}]}"#;
        assert_eq!(step_address(first, false), None);
        assert_eq!(step_address(first, true), None);
        assert_eq!(step_address("", true), None, "the method failed");
    }
}
