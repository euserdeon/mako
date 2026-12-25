//! The lines Sonari's menus have for the films and sounds of a page, and what waits for them: a menu
//! opens once its page said what is there (`media.rs`), or without them when it takes too long.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use shell_core::SonariStrings;
use shell_core::i18n::fill;
use shell_core::sonari::is_own_page;
use shell_ui::{AnchorPlacement, GlassMenuIcon, WebIcon};

use super::dialog::Answer;
use super::media::{Act, Found, Way};
use super::menus::{self, Action, Builder};
use super::web::{MenuTarget, PageMenuItem};
use super::{Damage, SonariApp, image, picture};
use crate::app_window::MakoAppWindow;

/// The longest a menu waits for its page.
const PATIENCE: Duration = Duration::from_millis(200);

/// How long the engine has to take a film's window away. It took it 7 ms.
const AWAY: Duration = Duration::from_millis(80);
/// The speeds offered, in hundredths.
const RATES: [u16; 8] = [25, 50, 75, 100, 125, 150, 175, 200];
/// How far Back and Forward go, in seconds; a film that has no more than that is not moved so.
const SKIP: i16 = 10;

/// The film or sound a menu is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Subject {
    pub tab: u64,
    /// Its tab is the one in front.
    pub front: bool,
    pub found: Found,
}

impl Subject {
    fn does(&self, act: Act) -> Action {
        Action::Media(self.tab, self.found.spot.clone(), act)
    }
}

/// A speed as it is read: `1.5×`.
fn speed(rate: u16, decimal: &str) -> String {
    let (whole, part) = (rate / 100, rate % 100);
    match part {
        0 => format!("{whole}×"),
        _ if part % 10 == 0 => format!("{whole}{decimal}{}×", part / 10),
        _ => format!("{whole}{decimal}{part:02}×"),
    }
}

/// Playing, its sound, moving through it, its speed and its subtitles.
fn playing(b: &mut Builder, t: &SonariStrings, it: &Subject) {
    let media = &it.found.media;
    let (words, icon) = if media.playing { (t.media_pause, WebIcon::Pause) } else { (t.media_play, WebIcon::Play) };
    b.item(words, icon, None, it.does(Act::Play(!media.playing)));
    let (words, icon) = if media.muted { (t.media_unmute, WebIcon::Sound) } else { (t.media_mute, WebIcon::Mute) };
    b.item(words, icon, None, it.does(Act::Mute(!media.muted)));
    if media.span > SKIP.unsigned_abs().into() {
        b.item(&fill(t.media_back, &[&SKIP]), WebIcon::SkipBack, None, it.does(Act::Skip(-SKIP)))
            .item(&fill(t.media_forward, &[&SKIP]), WebIcon::SkipForward, None, it.does(Act::Skip(SKIP)));
    }
    // What goes on now is seen as it comes.
    if !media.live {
        b.submenu(t.media_speed, WebIcon::Speed, |b| {
            let mut rates = RATES.to_vec();
            if !rates.contains(&media.rate) && media.rate > 0 {
                rates.push(media.rate);
                rates.sort_unstable();
            }
            for rate in rates {
                b.item_with(&speed(rate, t.decimal_mark), GlassMenuIcon::None, None, it.does(Act::Rate(rate)), rate == media.rate, true);
            }
        });
    }
    if !media.tracks.is_empty() {
        b.submenu(t.media_subtitles, WebIcon::Captions, |b| {
            let none = !media.tracks.iter().any(|(_, on)| *on);
            b.item_with(t.media_subtitles_off, GlassMenuIcon::None, None, it.does(Act::Track(None)), none, true).separator();
            for (n, (name, on)) in media.tracks.iter().enumerate() {
                let name = if name.trim().is_empty() { fill(t.media_subtitles_nth, &[&(n + 1)]) } else { name.clone() };
                b.item_with(&name, GlassMenuIcon::None, None, it.does(Act::Track(Some(n))), *on, true);
            }
        });
    }
}

/// Into a window of its own, or back from there. Greyed when it cannot, and why when the site is
/// who does not let it.
fn pip(b: &mut Builder, t: &SonariStrings, it: &Subject) {
    let (words, on, can) = match it.found.media.pip {
        Way::In => (t.media_pip_leave, false, true),
        Way::Can => (t.ctx_pip, true, true),
        Way::Refused => (t.media_pip_refused, true, false),
        Way::None => (t.ctx_pip, true, false),
    };
    if it.found.media.film {
        b.item_with(words, WebIcon::PictureInPicture, None, it.does(Act::Pip(on)), false, can);
    }
}

/// Over the whole screen, or back from there: only what is in front.
fn full(b: &mut Builder, t: &SonariStrings, it: &Subject) {
    let way = it.found.media.full;
    if it.found.media.film && it.front {
        let words = if way == Way::In { t.media_full_leave } else { t.media_full };
        b.item_with(words, WebIcon::FullScreen, None, it.does(Act::Full(way != Way::In)), false, matches!(way, Way::Can | Way::In));
    }
}

fn loops(b: &mut Builder, t: &SonariStrings, it: &Subject) {
    let media = &it.found.media;
    if !media.live {
        b.item_with(t.ctx_loop, WebIcon::Repeat, None, it.does(Act::Loops(!media.loops)), media.loops, true);
    }
}

/// The picture it shows now. Greyed for a protected film, and for one the page may not read.
fn pictures(b: &mut Builder, t: &SonariStrings, it: &Subject) {
    let media = &it.found.media;
    if media.film {
        b.separator()
            .item_with(t.media_copy_picture, WebIcon::Picture, None, it.does(Act::CopyPicture), false, media.picture)
            .item_with(t.media_keep_picture, WebIcon::Save, None, it.does(Act::KeepPicture), false, media.picture);
    }
}

fn address(b: &mut Builder, t: &SonariStrings, it: &Subject, save: impl FnOnce(&mut Builder)) {
    let media = &it.found.media;
    if let Some(source) = &media.source {
        let words = if media.film { t.media_open_film } else { t.media_open_sound };
        b.separator().item(words, WebIcon::NewTab, None, Action::OpenLinkInTab(source.clone()));
    }
    save(b);
    if let Some(source) = &media.source {
        b.item(t.ctx_copy_media_address, WebIcon::Link, None, Action::CopyText(source.clone()));
    }
}

/// All there is for the film or sound that was clicked itself; `save` puts the engine's line that
/// saves it.
pub(super) fn lines(b: &mut Builder, t: &SonariStrings, it: &Subject, save: impl FnOnce(&mut Builder)) {
    playing(b, t, it);
    b.separator();
    pip(b, t, it);
    full(b, t, it);
    b.separator();
    loops(b, t, it);
    b.item_with(t.ctx_show_controls, WebIcon::Sliders, None, it.does(Act::Controls(!it.found.media.controls)), it.found.media.controls, true);
    pictures(b, t, it);
    address(b, t, it, |b| {
        b.separator();
        save(b);
    });
}

/// For one in a menu about something else: Picture in Picture at hand, the rest in a submenu. Its
/// site has its own controls over it, so the engine's are not offered.
pub(super) fn beside(b: &mut Builder, t: &SonariStrings, it: &Subject) {
    let film = it.found.media.film;
    pip(b, t, it);
    let (words, icon) = if film { (t.media_film, WebIcon::Film) } else { (t.media_sound, WebIcon::Sound) };
    b.submenu(words, icon, |b| {
        playing(b, t, it);
        if !it.found.media.live || film && it.front {
            b.separator();
        }
        full(b, t, it);
        loops(b, t, it);
        pictures(b, t, it);
        address(b, t, it, |_| {});
    });
}

/// A menu that opens once its page answered.
enum Menu {
    /// The page's own, where it was clicked.
    Page { request: u64, items: Vec<PageMenuItem>, target: Box<MenuTarget> },
    /// A tab's.
    Tab,
    /// The one at the start of the address field.
    Options,
}

struct Wait {
    ask: u64,
    since: Instant,
    tab: u64,
    at: (f32, f32),
    menu: Menu,
    found: Option<Found>,
}

/// What was asked of the pages about their films, and not answered yet.
#[derive(Default)]
pub(super) struct Asked {
    count: u64,
    menu: Option<Wait>,
    /// The tabs about to sleep, by question: not one whose film is in a window of its own.
    naps: HashMap<u64, u64>,
    /// The tab whose film left its window, and when.
    back: Option<(u64, Instant)>,
}

impl SonariApp {
    fn next_ask(&mut self) -> u64 {
        self.asked_media.count += 1;
        self.asked_media.count
    }

    /// Holds `menu` until page `tab` said what film it has, or for [`PATIENCE`]. `asked` when the
    /// page is being asked.
    fn wait_for_film(&mut self, window: &mut MakoAppWindow, wait: Wait, asked: bool) {
        self.drop_waiting_menu();
        if asked {
            self.web.wake_in(PATIENCE);
            self.asked_media.menu = Some(wait);
        } else {
            self.open_waited(window, wait);
        }
    }

    /// The menu that waits opens no more: another took its place, or its tab went.
    pub(super) fn drop_waiting_menu(&mut self) {
        if let Some(Wait { menu, .. }) = self.asked_media.menu.take() {
            match menu {
                Menu::Page { request, .. } => self.web.answer(request, Answer::Cancel),
                Menu::Tab => self.groups.menu_line = None,
                Menu::Options => {}
            }
        }
    }

    /// The page was right-clicked: its menu, with what there is for the film where it was.
    pub(super) fn page_menu_asked(&mut self, window: &mut MakoAppWindow, request: u64, tab: u64, items: Vec<PageMenuItem>, mut target: Box<MenuTarget>) {
        // As the page counts, which in a viewport is not as the window does.
        let dot = self.web.dot(tab);
        target.at = ((target.at.0 as f32 / dot).round() as i32, (target.at.1 as f32 / dot).round() as i32);
        let ask = self.next_ask();
        // Words and fields have menus of their own, whatever they lie over.
        let asked = !target.editable && target.selection.is_none() && self.web.media_at(tab, ask, target.at);
        let wait = Wait { ask, since: Instant::now(), tab, at: self.page_pointer, menu: Menu::Page { request, items, target }, found: None };
        self.wait_for_film(window, wait, asked);
    }

    /// Tab `tab`'s menu, at `at`.
    pub(super) fn tab_menu_asked(&mut self, window: &mut MakoAppWindow, tab: u64, at: (f32, f32)) {
        let line = self.groups.menu_line.take();
        let ask = self.next_ask();
        let web = self.tabs.get(tab).is_some_and(|tab| !is_own_page(&tab.url));
        let asked = web && self.web.media_best(tab, ask);
        self.wait_for_film(window, Wait { ask, since: Instant::now(), tab, at, menu: Menu::Tab, found: None }, asked);
        self.groups.menu_line = line;
    }

    /// The menu at the start of the address field, of the page in front.
    pub(super) fn options_asked(&mut self, window: &mut MakoAppWindow, tab: u64) {
        let ask = self.next_ask();
        let asked = self.page_in_front() == Some(tab) && self.web.media_best(tab, ask);
        self.wait_for_film(window, Wait { ask, since: Instant::now(), tab, at: (0.0, 0.0), menu: Menu::Options, found: None }, asked);
    }

    /// Opens the menu that waits, when its page took too long.
    pub(super) fn waited_enough(&mut self, window: &mut MakoAppWindow) {
        if let Some(wait) = self.asked_media.menu.take_if(|wait| wait.since.elapsed() >= PATIENCE) {
            self.open_waited(window, wait);
        }
        if let Some((id, _)) = self.asked_media.back.take_if(|(_, since)| since.elapsed() >= AWAY)
            && !self.web.film_out(id)
            && self.tabs.get(id).is_some()
        {
            if self.tabs.active_id() != Some(id) {
                self.bring_tab(window, id, true);
            }
            window.focus_and_restore();
        }
    }

    /// A page said what film it has, `last` when that is its last word.
    pub(super) fn media_said(&mut self, window: &mut MakoAppWindow, ask: u64, found: Option<Found>, last: bool) {
        if last && let Some(tab) = self.asked_media.naps.remove(&ask) {
            let out = found.is_some_and(|found| found.media.pip == Way::In);
            return self.sleeps_unless(tab, out);
        }
        if let Some(wait) = self.asked_media.menu.as_mut().filter(|wait| wait.ask == ask) {
            wait.found = found;
            if last && let Some(wait) = self.asked_media.menu.take() {
                self.open_waited(window, wait);
            }
        }
    }

    fn open_waited(&mut self, window: &mut MakoAppWindow, wait: Wait) {
        let Wait { tab, at, menu, found, .. } = wait;
        let front = self.tabs.active_id() == Some(tab);
        let film = found.map(|found| Subject { tab, front, found });
        match menu {
            Menu::Page { request, items, target } => self.open_page_menu(window, request, tab, &items, &MenuTarget { film, ..*target }, at),
            Menu::Tab => {
                if let Some(it) = self.tabs.get(tab).cloned() {
                    let around = menus::Around { film, ..self.around_tab(tab) };
                    self.pending_menu = Some(menus::tab_menu(self.strings(), &it, &around).pending(at, AnchorPlacement::Cursor));
                    self.damage.mark(Damage::Full);
                } else {
                    self.groups.menu_line = None;
                }
            }
            Menu::Options if front => self.show_page_options(film.as_ref()),
            Menu::Options => {}
        }
    }

    /// Something chosen for a film or sound was done, or it would not have it.
    pub(super) fn media_done(&mut self, id: u64, act: Act, done: bool, picture: &str) {
        match act {
            _ if !done || act.reads() && picture.is_empty() => self.say(self.strings().media_refused),
            Act::CopyPicture => match picture::from_data(picture) {
                Some(picture) => image::copy_away(picture.bytes),
                None => self.say(self.strings().media_refused),
            },
            Act::KeepPicture => {
                let title = self.tabs.get(id).map_or("", |tab| tab.title.trim());
                let name = if title.is_empty() { self.strings().media_film } else { title };
                self.web.media_keep(id, picture, &format!("{name}.png"));
            }
            _ => {}
        }
    }

    /// A film left its window and goes on: the person clicked its way back to the tab, which the
    /// engine leaves where it is, or another film took its place there. The window tells, once it had
    /// the time to go.
    pub(super) fn media_back(&mut self, id: u64) {
        self.asked_media.back = Some((id, Instant::now()));
        self.web.wake_in(AWAY);
    }

    /// Tab `id` was in the back long enough to sleep: it does, unless its film is in a window of its
    /// own, which would go with the page.
    pub(super) fn lay_to_sleep(&mut self, id: u64) {
        if self.asked_media.naps.values().any(|tab| *tab == id) {
            return;
        }
        let ask = self.next_ask();
        if self.web.media_best(id, ask) {
            self.asked_media.naps.insert(ask, id);
        } else {
            self.sleeps_unless(id, false);
        }
    }

    fn sleeps_unless(&mut self, id: u64, film_out: bool) {
        let still = self.tabs.active_id() != Some(id) && self.tabs.get(id).is_some_and(|tab| !tab.playing_audio && !tab.loading);
        if film_out || !still {
            // Not asked again until it has been in the back as long once more.
            self.rest.used(id, Instant::now());
        } else {
            // Its page goes, and all it held: the tab keeps its address, title and icon, and loads
            // again when it is looked at, as Chrome's Memory Saver does.
            self.web.close(id);
            self.asleep.insert(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sonari::media::Media;
    use crate::sonari::web::TargetKind;
    use shell_core::Language;
    use shell_core::i18n::sonari_strings_in;
    use shell_core::sonari::Tabs;
    use shell_ui::GlassMenuEntry;

    fn film() -> Media {
        Media {
            film: true,
            playing: true,
            rate: 100,
            controls: true,
            span: 600,
            pip: Way::Can,
            full: Way::Can,
            source: Some("https://a.com/x.mp4".into()),
            picture: true,
            tracks: vec![("Português".into(), true), (String::new(), false)],
            ..Media::default()
        }
    }

    fn about(media: Media) -> Subject {
        Subject { tab: 7, front: true, found: Found::there(media) }
    }

    /// The rows of `entries`, those of submenus after their own: words, what they do, whether they
    /// are ticked and whether they can be chosen.
    fn rows(b: &Builder) -> Vec<(String, Action, bool, bool)> {
        fn walk(entries: &[GlassMenuEntry], actions: &[(u32, Action)], out: &mut Vec<(String, Action, bool, bool)>) {
            assert!(!matches!(entries.first(), Some(GlassMenuEntry::Separator)) && !matches!(entries.last(), Some(GlassMenuEntry::Separator)), "no line at an end");
            for pair in entries.windows(2) {
                assert!(!matches!(pair, [GlassMenuEntry::Separator, GlassMenuEntry::Separator]), "no two lines together");
            }
            for entry in entries {
                match entry {
                    GlassMenuEntry::Item { id, label, checked, enabled, .. } => {
                        assert!(!label.trim().is_empty());
                        let action = actions.iter().find(|(n, _)| n == id).expect("it does something").1.clone();
                        out.push((label.clone(), action, *checked, *enabled));
                    }
                    GlassMenuEntry::Submenu { items, .. } => walk(items, actions, out),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(&b.entries, &b.actions, &mut out);
        out
    }

    fn acts(b: &Builder) -> Vec<Act> {
        rows(b)
            .into_iter()
            .filter_map(|row| match row.1 {
                Action::Media(7, _, act) => Some(act),
                _ => None,
            })
            .collect()
    }

    fn clicked(t: &'static SonariStrings, it: &Subject) -> Builder {
        let target = MenuTarget { film: Some(it.clone()), kind: TargetKind::Media, ..Default::default() };
        menus::page_context_menu(t, &target, &[], "Google", false, (true, true))
    }

    fn next_to(t: &SonariStrings, it: &Subject) -> Builder {
        let mut b = Builder::default();
        beside(&mut b, t, it);
        b
    }

    #[test]
    fn a_speed_reads_as_the_language_writes_numbers() {
        assert_eq!(speed(100, ","), "1×");
        assert_eq!(speed(150, ","), "1,5×");
        assert_eq!(speed(25, "."), "0.25×");
        assert_eq!(speed(105, "."), "1.05×");
    }

    #[test]
    fn a_film_clicked_has_all_that_can_be_done_to_it() {
        let t = sonari_strings_in(Language::PtBr);
        let b = clicked(t, &about(film()));
        let acts = acts(&b);
        for act in [
            Act::Play(false),
            Act::Mute(true),
            Act::Skip(-10),
            Act::Skip(10),
            Act::Rate(150),
            Act::Track(None),
            Act::Track(Some(1)),
            Act::Pip(true),
            Act::Full(true),
            Act::Loops(true),
            Act::Controls(false),
            Act::CopyPicture,
            Act::KeepPicture,
        ] {
            assert!(acts.contains(&act), "{act:?}");
        }
        let rows = rows(&b);
        let ticked: Vec<&str> = rows.iter().filter(|row| row.2).map(|row| row.0.as_str()).collect();
        assert_eq!(ticked, ["1×", "Português", t.ctx_show_controls]);
        assert!(rows.iter().any(|row| row.0 == "Legenda 2"), "subtitles with no name have their number");
        assert!(rows.iter().any(|row| row.1 == Action::OpenLinkInTab("https://a.com/x.mp4".into())));
        assert!(rows.iter().all(|row| row.3));
    }

    #[test]
    fn what_cannot_be_is_greyed_or_not_there() {
        let t = sonari_strings_in(Language::EnUs);
        let of = |media: Media| rows(&clicked(t, &about(media)));
        let row = |rows: &[(String, Action, bool, bool)], words: &str| rows.iter().find(|row| row.0 == words).map(|row| row.3);
        // Out already, it comes back; a site that does not let it is said to be who does not.
        assert_eq!(row(&of(Media { pip: Way::In, ..film() }), t.media_pip_leave), Some(true));
        let refused = of(Media { pip: Way::Refused, ..film() });
        assert_eq!((row(&refused, t.media_pip_refused), row(&refused, t.ctx_pip)), (Some(false), None));
        assert_eq!(row(&of(Media { pip: Way::None, ..film() }), t.ctx_pip), Some(false));
        // A protected film's picture cannot be had.
        let locked = of(Media { picture: false, ..film() });
        assert_eq!((row(&locked, t.media_copy_picture), row(&locked, t.media_keep_picture)), (Some(false), Some(false)));
        // What goes on now has one speed and no end to go round from, and moves only as far as it is kept.
        let live = clicked(t, &about(Media { live: true, span: 4, ..film() }));
        assert!(!acts(&live).iter().any(|act| matches!(act, Act::Rate(_) | Act::Loops(_) | Act::Skip(_))));
        assert!(acts(&clicked(t, &about(Media { live: true, ..film() }))).contains(&Act::Skip(-10)));
        // A sound has nothing to see.
        let sound = clicked(t, &about(Media { film: false, tracks: Vec::new(), ..film() }));
        assert!(!acts(&sound).iter().any(|act| matches!(act, Act::Pip(_) | Act::Full(_) | Act::CopyPicture | Act::KeepPicture | Act::Track(_))));
        assert!(rows(&sound).iter().any(|row| row.0 == t.media_open_sound));
        // A film made in the page has no address to open.
        assert!(!of(Media { source: None, ..film() }).iter().any(|row| matches!(row.1, Action::OpenLinkInTab(_) | Action::CopyText(_))));
    }

    #[test]
    fn a_speed_of_the_pages_own_is_among_those_offered() {
        let rows = rows(&clicked(sonari_strings_in(Language::PtBr), &about(Media { rate: 110, tracks: Vec::new(), ..film() })));
        let rates: Vec<(&str, bool)> = rows.iter().filter(|row| matches!(row.1, Action::Media(_, _, Act::Rate(_)))).map(|row| (row.0.as_str(), row.2)).collect();
        assert_eq!(rates[3..6], [("1×", false), ("1,1×", true), ("1,25×", false)]);
    }

    #[test]
    fn elsewhere_picture_in_picture_is_at_hand_and_the_rest_in_a_submenu() {
        for lang in Language::ALL {
            let t = sonari_strings_in(lang);
            for media in [film(), Media { live: true, source: None, ..film() }, Media { film: false, ..film() }, Media { film: false, live: true, span: 0, source: None, tracks: Vec::new(), ..film() }] {
                for front in [true, false] {
                    let it = Subject { front, ..about(media.clone()) };
                    let b = next_to(t, &it);
                    let here = b.entries.iter().filter(|e| matches!(e, GlassMenuEntry::Item { .. })).count();
                    assert_eq!(here, usize::from(media.film), "{lang:?}");
                    assert_eq!(b.entries.iter().filter(|e| matches!(e, GlassMenuEntry::Submenu { .. })).count(), 1);
                    let acts = acts(&b);
                    assert!(!acts.iter().any(|act| matches!(act, Act::Controls(_))), "its site has its own");
                    assert_eq!(acts.contains(&Act::Full(true)), media.film && front, "only what is in front fills the screen");
                }
            }
        }
    }

    #[test]
    fn a_tab_and_the_pages_menu_have_the_film_of_the_page() {
        let t = sonari_strings_in(Language::PtBr);
        let mut tabs = Tabs::new();
        let id = tabs.open("https://a.com", true);
        let tab = tabs.get(id).unwrap();
        let with = menus::Around { film: Some(about(film())), ..Default::default() };
        assert!(acts(&menus::tab_menu(t, tab, &with)).contains(&Act::Pip(true)));
        assert!(acts(&menus::tab_menu(t, tab, &menus::Around::default())).is_empty());
        let now = menus::PageNow { page: menus::Page::Plain, zoom: 100, ..Default::default() };
        assert!(acts(&menus::page_menu(t, &now, Some(&about(film())), &Some(Vec::new()))).contains(&Act::Pip(true)));
    }

    #[test]
    fn a_covered_film_leaves_the_page_its_own_menu() {
        let t = sonari_strings_in(Language::PtBr);
        let menu = |covered: bool, link: Option<String>| {
            let film = Some(about(Media { covered, ..film() }));
            let target = MenuTarget { page: "https://a.com/".into(), link, film, kind: TargetKind::Page, ..Default::default() };
            menus::page_context_menu(t, &target, &[], "Google", false, (true, true))
        };
        let covered = menu(true, None);
        assert!(acts(&covered).contains(&Act::Pip(true)) && rows(&covered).iter().any(|row| row.1 == Action::PageReload));
        // The film clicked itself is what the menu is about.
        let clicked = menu(false, None);
        assert!(acts(&clicked).contains(&Act::Controls(false)) && !rows(&clicked).iter().any(|row| row.1 == Action::PageReload));
        // A link comes first, whatever is under it.
        let link = menu(true, Some("https://a.com/b".into()));
        assert!(matches!(&link.entries[0], GlassMenuEntry::Item { label, .. } if label == t.ctx_open_link_tab));
        assert!(acts(&link).contains(&Act::Pip(true)));
    }
}
