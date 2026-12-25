//! What scrolls in the window glides to where it is sent, on the spring the Finder and Mako's own
//! Settings scroll on. One thing glides at a time, and whatever else moves it (another page, a list
//! that got shorter, something dragged at its edge) takes over from there.

use mako_ui::motion::{DampedSpring, SpringSpec};
use shell_core::sonari::start::WidgetId;

use super::{Damage, SonariApp, Surface};

/// What can be scrolled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Scrolls {
    Sidebar,
    Start,
    Overview,
    Settings,
    /// The pages beside the one shown in the settings.
    Beside,
    Downloads,
    History,
    Favorites,
    Welcome,
    /// The privacy report, and the list of its popover.
    Report,
    Trackers,
    /// A site's own settings.
    Site,
    FavoritesMenu,
    /// The tab bar, with more tabs than fit.
    Tabs,
    Widget(WidgetId),
}

/// What is on its way.
pub(super) struct Glide {
    on: Option<Scrolls>,
    spring: DampedSpring,
    /// Where it was put last: anywhere else, and something else moved it.
    put: f32,
    /// Sent by a finger on a touchpad, which moves things itself.
    fine: bool,
    /// Where the pointer was over it: what comes under it lights up.
    pub(super) over: Option<(f32, f32)>,
}

impl Default for Glide {
    fn default() -> Self {
        Self { on: None, spring: DampedSpring::new(0.0, SpringSpec::SMOOTH_SCROLL), put: 0.0, fine: false, over: None }
    }
}

impl Glide {
    pub(super) const fn moving(&self) -> bool {
        self.on.is_some()
    }

    pub(super) fn stop(&mut self) {
        self.on = None;
    }

    /// Where `what`, now at `now`, will be once still.
    pub(super) fn end(&self, what: Scrolls, now: f32) -> f32 {
        if self.on == Some(what) && self.put == now { self.spring.target } else { now }
    }

    /// Sends `what` from `now` to `to`. What it is to be at right away, when it is not to glide.
    fn send(&mut self, what: Scrolls, now: f32, to: f32, still: bool) -> Option<f32> {
        if still {
            self.on = None;
            return (to != now).then_some(to);
        }
        if self.on != Some(what) || self.put != now {
            self.spring.snap(now);
            self.put = now;
        }
        self.spring.set_target(to);
        self.on = self.spring.is_moving().then_some(what);
        // Less than the spring tells apart.
        (self.on.is_none() && to != now).then_some(to)
    }

    /// Where what glides is `dt` seconds on, being at `now` with `most` to go through.
    fn step(&mut self, now: f32, most: f32, dt: f32) -> Option<f32> {
        if self.put != now {
            self.on = None;
            return None;
        }
        self.spring.step(dt);
        // On whole pixels until it is there: letters between two of them would shimmer.
        let at = if self.spring.is_moving() { self.spring.value.round() } else { self.spring.target };
        self.put = at.clamp(0.0, most);
        if !self.spring.is_moving() {
            self.on = None;
        }
        (self.put != now).then_some(self.put)
    }
}

impl SonariApp {
    /// Where `what` is, and how far it goes. None when it is not on screen.
    fn scroll_of(&mut self, what: Scrolls) -> Option<(f32, f32)> {
        let room = self.layout.page.height;
        let page = |of: Surface| (self.surface() == of).then_some(());
        let (now, most) = match what {
            Scrolls::Sidebar => {
                let (geom, _) = self.layout.sidebar.and(self.surfaces.sidebar.as_ref())?;
                (self.sidebar_scroll, geom.height - geom.list.height)
            }
            Scrolls::Start => (self.start_scroll, page(Surface::Start).and(self.surfaces.start.as_ref())?.1.height - room),
            Scrolls::Overview => (self.overview_scroll, page(Surface::Overview).map(|()| self.overview_geom().height)? - room),
            Scrolls::Downloads => (self.downloads_scroll, page(Surface::Downloads).and(self.surfaces.downloads.as_ref())?.height - room),
            Scrolls::History => (self.history_scroll, page(Surface::History).and(self.surfaces.history.as_ref())?.height - room),
            Scrolls::Favorites => (self.fav_page.scroll, page(Surface::Favorites).and(self.surfaces.favorites.as_ref())?.height - room),
            Scrolls::Settings | Scrolls::Beside => {
                let (_, geom) = page(Surface::Settings).and(self.surfaces.prefs.as_ref()).filter(|_| !self.prefs_was().1)?;
                if what == Scrolls::Beside { (self.prefs_side_scroll, geom.side_most()) } else { (self.prefs_scroll, geom.most()) }
            }
            Scrolls::Welcome => self.welcome.scroll()?,
            Scrolls::Report => self.privacy.report_scroll()?,
            Scrolls::Trackers => self.privacy.panel_scroll()?,
            Scrolls::Site => self.site_panel.as_ref().zip(self.site_geom.as_ref()).map(|(panel, geom)| (panel.scroll, geom.most_scroll))?,
            Scrolls::FavoritesMenu => self.fav_menu.as_ref().zip(self.fav_menu_geom.as_ref()).map(|(menu, geom)| (menu.scroll, geom.most_scroll))?,
            Scrolls::Tabs => self.on_bar().then(|| self.bar.scrolled())?,
            Scrolls::Widget(id) => {
                page(Surface::Start)?;
                (self.live.scroll.get(&id).copied().unwrap_or(0.0), self.widget_most(id))
            }
        };
        Some((now, most.max(0.0)))
    }

    fn put_scroll(&mut self, what: Scrolls, to: f32) {
        let over = self.glide.over;
        match what {
            Scrolls::Sidebar => self.sidebar_scroll = to,
            Scrolls::Start => self.start_scroll = to,
            Scrolls::Overview => self.overview_scroll = to,
            Scrolls::Downloads => self.downloads_scroll = to,
            Scrolls::History => self.history_scroll = to,
            Scrolls::Favorites => self.fav_page.scroll = to,
            Scrolls::Settings => self.prefs_scroll = to,
            Scrolls::Beside => self.prefs_side_scroll = to,
            Scrolls::Welcome => {
                self.welcome.scroll_to(to);
                self.list_dirty = true;
                return;
            }
            Scrolls::Report => {
                self.privacy.scroll_report_to(to);
                self.list_dirty = true;
                return;
            }
            Scrolls::Trackers => {
                self.privacy.scroll_panel_to(to);
                self.list_dirty = true;
                if let Some((x, y)) = over {
                    self.privacy_hover(x, y);
                }
                return;
            }
            Scrolls::Site => {
                if let Some(panel) = self.site_panel.as_mut() {
                    panel.scroll = to;
                }
                self.list_dirty = true;
                if let Some((x, y)) = over {
                    self.site_hover(x, y);
                }
                return;
            }
            Scrolls::FavoritesMenu => {
                if let Some(menu) = self.fav_menu.as_mut() {
                    menu.scroll = to;
                }
                self.list_dirty = true;
                return;
            }
            Scrolls::Tabs => {
                self.bar.scroll_to(to);
                self.lay_out(false);
                self.follow_pointer();
                self.mark_chrome();
                return;
            }
            Scrolls::Widget(id) => {
                self.live.scroll.insert(id, to);
                self.page_hover = None;
                self.mark_widgets();
                return;
            }
        }
        self.damage.mark(Damage::Full);
    }

    /// What `turn` does is done by the wheel over `(x, y)`, turned by `delta` notches.
    pub(super) fn wheeled<T>(&mut self, (x, y): (f32, f32), delta: f32, turn: impl FnOnce(&mut Self) -> T) -> T {
        // A touchpad tells of parts of a notch, many a second.
        (self.glide.fine, self.glide.over) = (delta.abs() < 0.9, Some((x, y)));
        let done = turn(self);
        self.glide.fine = false;
        done
    }

    /// Scrolls `what` by `by`, past what it has yet to go. Whether there was anywhere to go.
    pub(super) fn glide_by(&mut self, what: Scrolls, by: f32) -> bool {
        // A wheel turned sideways turns by nothing up or down.
        let Some((now, most)) = self.scroll_of(what).filter(|_| by != 0.0) else {
            return false;
        };
        let end = self.glide.end(what, now).clamp(0.0, most);
        let to = (end + by).clamp(0.0, most);
        self.glide_in(what, to, (now, most));
        (to - end).abs() >= 0.5
    }

    /// Scrolls `what` to `to`.
    pub(super) fn glide_to(&mut self, what: Scrolls, to: f32) {
        if let Some(of) = self.scroll_of(what) {
            self.glide_in(what, to, of);
        }
    }

    /// Scrolls `what` to `to`, when it is at `now` with `most` to go through.
    pub(super) fn glide_in(&mut self, what: Scrolls, to: f32, (now, most): (f32, f32)) {
        let still = self.glide.fine || self.reduced_motion();
        if let Some(at) = self.glide.send(what, now, to.clamp(0.0, most), still) {
            self.put_scroll(what, at);
        }
    }

    pub(super) fn step_glide(&mut self, dt: f32) {
        let Some(what) = self.glide.on else {
            return;
        };
        match self.scroll_of(what) {
            Some((now, most)) => {
                if let Some(at) = self.glide.step(now, most, dt) {
                    self.put_scroll(what, at);
                }
            }
            None => self.glide.stop(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: f32 = 1.0 / 120.0;

    /// Goes on until it is still: every place it was at.
    fn run(glide: &mut Glide, mut now: f32, most: f32) -> Vec<f32> {
        let mut seen = Vec::new();
        while glide.moving() {
            now = glide.step(now, most, FRAME).unwrap_or(now);
            seen.push(now);
            assert!(seen.len() < 200, "it settles");
        }
        seen
    }

    #[test]
    fn it_glides_there_and_stops() {
        let mut glide = Glide::default();
        assert_eq!(glide.send(Scrolls::History, 0.0, 192.0, false), None, "nothing jumps");
        assert_eq!(glide.end(Scrolls::History, 0.0), 192.0);
        let seen = run(&mut glide, 0.0, 1000.0);
        assert!(seen.len() > 12 && seen[0] < 20.0, "{seen:?}");
        assert!(seen.windows(2).all(|pair| pair[0] <= pair[1]), "always onwards: {seen:?}");
        assert_eq!(seen.last(), Some(&192.0));
        assert!(!glide.moving() && glide.step(192.0, 1000.0, FRAME).is_none(), "no more frames");
    }

    #[test]
    fn a_turn_on_the_way_adds_to_where_it_is_going() {
        let mut glide = Glide::default();
        glide.send(Scrolls::Downloads, 0.0, 64.0, false);
        let now = (0..4).fold(0.0, |now, _| glide.step(now, 500.0, FRAME).unwrap_or(now));
        assert!(now > 0.0 && now < 64.0);
        let end = glide.end(Scrolls::Downloads, now);
        glide.send(Scrolls::Downloads, now, end + 64.0, false);
        assert_eq!(run(&mut glide, now, 500.0).last(), Some(&128.0));
        // It is another thing's turn: the first is where it was left.
        assert_eq!(glide.end(Scrolls::History, 30.0), 30.0);
    }

    #[test]
    fn whatever_else_moves_it_takes_over() {
        let mut glide = Glide::default();
        glide.send(Scrolls::Sidebar, 100.0, 300.0, false);
        let now = glide.step(100.0, 900.0, FRAME).unwrap_or(100.0);
        // The page starts from the top again.
        assert_eq!(glide.step(0.0, 900.0, FRAME), None, "from {now}");
        assert!(!glide.moving());
        // Its list got shorter on the way.
        glide.send(Scrolls::Sidebar, 0.0, 300.0, false);
        assert_eq!(run(&mut glide, 0.0, 120.5).last(), Some(&120.5), "to the very end");
    }

    #[test]
    fn a_finger_and_reduced_motion_move_it_at_once() {
        let mut glide = Glide::default();
        assert_eq!(glide.send(Scrolls::Site, 10.0, 17.0, true), Some(17.0));
        assert!(!glide.moving());
        assert_eq!(glide.send(Scrolls::Site, 17.0, 17.0, true), None);
        assert_eq!(glide.send(Scrolls::Site, 17.0, 17.2, false), Some(17.2), "too little to be seen");
        assert!(!glide.moving());
    }
}
