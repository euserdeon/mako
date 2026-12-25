//! What the window does for the card of a page's translation: opening it from its button in the
//! Smart Search field, its clicks and keys, and the menus of the languages. What a choice does to
//! the page is `translate_ui.rs`; what the card is and how it is drawn, `translate_card.rs`.

use mako_ui::canvas::Canvas;
use mako_ui::geom::RectF;
use mako_ui::motion::MotionPreference;
use shell_core::i18n::{Language, fill};
use shell_core::sonari::settings::site_key;
use shell_core::sonari::translate as tongues;
use shell_ui::{GlassMenuIcon, WebIcon};

use super::menus::{Action, Builder};
use super::translate_card::{self, Card, Part, Pens, Say};
use super::translate_packs::PackState;
use super::translate_ui::{Mark, Stage, TranslateAct};
use super::{Command, Damage, SonariApp, command_for};
use crate::app_window::{MakoAppWindow, WinModifiers, vk};

/// How many times the card waits to be drawn for the button it hangs from. The field may be saying
/// something in its place: then it hangs from the field's end.
const WAITS: u8 = 3;

impl SonariApp {
    /// What the card has to say of page `id`; none of one of Sonari's own.
    fn translate_say(&self, id: u64) -> Option<Say> {
        let url = self.page_url(id)?;
        let site = site_key(url).or_else(|| self.tabs.get(id).map(|tab| tab.title.clone())).unwrap_or_default();
        let met = self.translation.met.get(&id).copied().unwrap_or_default();
        let (route, packs) = (self.page_route(id), self.web.packs());
        let missing: u64 = route.iter().flatten().filter(|pack| packs.state(pack) != PackState::Ready).map(|pack| pack.packed()).sum();
        Some(Say {
            site,
            from: met.from,
            picked: met.picked,
            into: self.page_into(id),
            stage: met.stage,
            can: route.is_some(),
            missing: (missing > 0).then(|| tongues::megabytes(missing)),
            here: if let Mark::Fetching(here) = self.translate_mark() { here } else { 0.0 },
            trouble: met.trouble,
        })
    }

    /// The button in the field was clicked, or the line of a menu that is for this: the card opens
    /// for the page in front, or closes.
    pub(super) fn toggle_translate_card(&mut self, window: &mut MakoAppWindow) {
        if self.translation.card.is_some() {
            self.close_translate_card();
            return self.focus_page(window);
        }
        let Some((id, say)) = self.page_in_front().and_then(|id| Some((id, self.translate_say(id)?))) else {
            return;
        };
        self.close_popovers();
        self.translation.card = Some(Card::new(id, &say));
        self.rest_pointer();
        // Its keys are the card's while it is open, and not the page's.
        self.blur_address();
        window.take_keyboard_focus();
        self.translation_changed();
    }

    pub(super) fn close_translate_card(&mut self) {
        if self.translation.card.take().is_some() {
            self.translation.card_geom = None;
            self.list_dirty = true;
            self.mark_chrome();
        }
    }

    /// A press while the card is open. True when it was on the card (or closed it).
    pub(super) fn translate_press(&mut self, window: &mut MakoAppWindow, x: f32, y: f32) -> bool {
        let Some(geom) = &self.translation.card_geom else {
            return false;
        };
        if !geom.contains(x, y) {
            // A click anywhere else closes it, as a popover; one on what opens it does no more.
            let on_chip = self.scene.translate_chip.is_some_and(|chip| chip.contains(x, y));
            self.close_translate_card();
            if on_chip {
                self.focus_page(window);
            }
            return on_chip;
        }
        let part = self.translate_part(x, y);
        if let Some(card) = self.translation.card.as_mut() {
            // The keyboard goes on from what was clicked, with no ring round it.
            (card.focus, card.hover) = (None, part);
            self.list_dirty = true;
        }
        match part {
            // A list opens on the press, as every pop-up button's.
            Some(part @ (Part::From | Part::Into | Part::More)) => self.activate_translate(window, part),
            Some(part) => {
                if let Some(card) = self.translation.card.as_mut() {
                    card.pressed = Some(part);
                }
                window.capture_pointer();
            }
            None => {}
        }
        true
    }

    /// The button was let go: what it was pressed on is done, if it is still there.
    pub(super) fn translate_release(&mut self, window: &mut MakoAppWindow, x: f32, y: f32) -> bool {
        let Some(part) = self.translation.card.as_mut().and_then(|card| card.pressed.take()) else {
            return false;
        };
        window.release_pointer();
        self.list_dirty = true;
        if self.translate_part(x, y) == Some(part) {
            self.activate_translate(window, part);
        }
        true
    }

    /// The pointer is not the window's any more: nothing is held.
    pub(super) fn translate_let_go(&mut self) {
        if let Some(card) = self.translation.card.as_mut() {
            self.list_dirty |= card.pressed.take().is_some();
        }
    }

    /// What of the card is at `(x, y)` and does something now.
    fn translate_part(&self, x: f32, y: f32) -> Option<Part> {
        let (card, geom) = self.translation.card.as_ref().zip(self.translation.card_geom.as_ref())?;
        geom.part_at(&self.translate_say(card.tab)?, x, y)
    }

    pub(super) fn translate_hover(&mut self, x: f32, y: f32) {
        if self.translation.card.is_none() {
            return;
        }
        let part = self.translate_part(x, y);
        if let Some(card) = self.translation.card.as_mut() {
            let part = self.pointer_rest.choose(part, card.hover);
            self.list_dirty |= std::mem::replace(&mut card.hover, part) != part;
        }
    }

    /// Does what `part` of the card is for.
    fn activate_translate(&mut self, window: &mut MakoAppWindow, part: Part) {
        let Some(id) = self.translation.card.as_ref().map(|card| card.tab) else {
            return;
        };
        let stage = self.translation.met.get(&id).map(|met| met.stage).unwrap_or_default();
        match part {
            Part::From | Part::Into => self.open_tongues(id, part),
            Part::More => {
                if let Some(at) = self.translation.card_geom.as_ref().map(|geom| geom.part_in_window(part)) {
                    self.open_translate_more(at);
                }
            }
            Part::Turn | Part::Action if stage == Stage::Written => self.translate_now(id),
            Part::Turn | Part::Action => self.translate_act(window, TranslateAct::Original),
            Part::Cancel => self.translate_act(window, TranslateAct::StopFetching),
        }
        self.translation_changed();
    }

    /// The languages page `id` may be in, or be read in, under that part of the card: the one it is
    /// first, then those that are on this computer, the commonest and all the others.
    fn open_tongues(&mut self, id: u64, part: Part) {
        let Some(at) = self.translation.card_geom.as_ref().map(|geom| geom.part_in_window(part)) else {
            return;
        };
        let (t, packs) = (self.strings(), self.web.packs());
        let from = self.translation.met.get(&id).and_then(|met| met.from);
        let into = self.page_into(id);
        let (now, all) = if part == Part::From {
            (from, tongues::sources(into).into_iter().filter(|code| *code != into).collect::<Vec<_>>())
        } else {
            let can = |code: &&'static str| from.is_none_or(|from| tongues::route(from, code).is_some());
            (Some(into), tongues::targets().into_iter().filter(can).collect())
        };
        let ready = |code: &'static str| {
            let route = match part {
                Part::From => tongues::route(code, into),
                _ => tongues::route(from.unwrap_or(tongues::HUB), code),
            };
            route.is_some_and(|route| packs.has(&route))
        };
        let others = tongues::by_name(t.tongues, &all.into_iter().filter(|code| now != Some(*code)).collect::<Vec<_>>());
        let (here, rest): (Vec<_>, Vec<_>) = others.into_iter().partition(|code| ready(code));
        let (common, more): (Vec<_>, Vec<_>) = rest.into_iter().partition(|code| tongues::POPULAR.contains(code));
        let mut b = Builder::default();
        let line = |b: &mut Builder, code: &'static str| {
            let act = if part == Part::From { TranslateAct::From(code) } else { TranslateAct::Into(code) };
            b.item_with(&tongues::name_alone(t.tongues, code), GlassMenuIcon::tongue(code), None, Action::Translate(act), now == Some(code), true);
        };
        if let Some(now) = now {
            line(&mut b, now);
        }
        for (heading, codes) in [(t.tr_here, here), (t.tr_popular, common), (t.tr_more, more)] {
            if !codes.is_empty() {
                b.section(heading);
                codes.into_iter().for_each(|code| line(&mut b, code));
            }
        }
        self.menu_below(at, b);
    }

    /// What is seldom wanted of it, under `at`: the pages to leave as they are, and the settings.
    pub(super) fn open_translate_more(&mut self, at: RectF) {
        let Some((now, url)) = self.translate_state().zip(self.page_in_front().and_then(|id| self.page_url(id))) else {
            return;
        };
        let (t, mut b) = (self.strings(), Builder::default());
        if let Some(from) = now.from.filter(|from| *from != now.into) {
            let left = self.settings().translate.leaves(from);
            let words = fill(t.tr_never_language, &[&now.named(t, from)]);
            b.item_with(&words, WebIcon::LeaveTongue, None, Action::Translate(TranslateAct::NeverLanguage(!left)), left, true);
        }
        if site_key(url).is_some() {
            let left = !self.settings().translates(url);
            b.item_with(t.tr_never_site, WebIcon::LeaveSite, None, Action::Translate(TranslateAct::NeverSite(!left)), left, true);
        }
        b.separator().item(t.tr_settings, WebIcon::Globe, None, Action::Translate(TranslateAct::Languages));
        self.menu_below(at, b);
    }

    /// A key while the card is open. True when it was its.
    pub(super) fn translate_key(&mut self, window: &mut MakoAppWindow, key: u16, mods: WinModifiers) -> bool {
        let Some(say) = self.translation.card.as_ref().and_then(|card| self.translate_say(card.tab)) else {
            return false;
        };
        match command_for(key, mods) {
            Some(Command::ZoomIn | Command::ZoomOut | Command::ActualSize) => return false,
            Some(_) => {
                self.close_translate_card();
                return false;
            }
            None => {}
        }
        let Some(card) = self.translation.card.as_mut() else {
            return false;
        };
        // It goes on from where the mouse is.
        let from = card.focus.or(card.hover);
        let to = match key {
            vk::TAB => translate_card::beside(&say, from, if mods.shift { -1 } else { 1 }),
            vk::RIGHT | vk::DOWN => translate_card::beside(&say, from, 1),
            vk::LEFT | vk::UP => translate_card::beside(&say, from, -1),
            vk::HOME => translate_card::beside(&say, None, 1),
            vk::END => translate_card::beside(&say, None, -1),
            vk::ESCAPE => {
                self.close_translate_card();
                self.focus_page(window);
                return true;
            }
            vk::ENTER | vk::SPACE => {
                // Enter alone presses what is lit, as in every sheet.
                let lit = (key == vk::ENTER).then_some(Part::Action);
                if let Some(part) = card.focus.or(lit).filter(|part| say.answers(*part)) {
                    self.activate_translate(window, part);
                }
                return true;
            }
            _ => None,
        };
        if to.is_some() {
            (card.focus, card.hover) = (to, None);
            self.list_dirty = true;
        }
        true
    }

    /// What moves in the card goes on by `dt` seconds.
    pub(super) fn step_translate_card(&mut self, dt: f32) {
        if self.translation.card.as_ref().is_some_and(Card::moving) {
            let motion = MotionPreference::from_reduced(self.reduced_motion());
            if let Some(card) = self.translation.card.as_mut() {
                self.list_dirty |= card.step(dt, motion);
            }
        }
    }

    /// Draws the card in the layer over the page. False when it is not open.
    pub(super) fn show_translate_card(&mut self) -> bool {
        let front = self.page_in_front();
        let say = self.translation.card.as_ref().filter(|card| Some(card.tab) == front).and_then(|card| self.translate_say(card.tab));
        let Some(say) = say else {
            (self.translation.card, self.translation.card_geom) = (None, None);
            return false;
        };
        let t = self.strings();
        let palette = self.tokens_on(self.top_layer.as_ref());
        let (s, field, titled) = (self.scale, self.layout.address, self.lang == Language::PtBr);
        let Some(card) = self.translation.card.as_mut() else {
            return false;
        };
        card.follow(&say);
        card.hang(self.scene.translate_chip, WAITS, RectF::new(field.right() - field.height, field.y, field.height, field.height));
        let Some(button) = card.from else {
            return false;
        };
        let geom = translate_card::geometry(&mut self.scene.text, t, titled, &say, button, field.bottom(), self.layout.width, s);
        let (w, h) = (geom.layer.width as usize, geom.layer.height as usize);
        self.list_pixels.clear();
        self.list_pixels.resize(w * h, 0);
        let mut canvas = Canvas::new(&mut self.list_pixels, w, h);
        let mut pens = Pens { text: &mut self.scene.text, symbols: &mut self.scene.symbols, palette: &palette, glass: self.appearance.glass };
        translate_card::draw(&mut canvas, &mut pens, t, &say, card, &geom, s);
        if let Some(layer) = self.top_layer.as_mut() {
            let glass = super::glass::panel_glass(geom.in_window(), geom.layer, super::menu_look::radii(s).0);
            let _ = layer.show_panel(geom.layer.x as i32, geom.layer.y as i32, w as u32, h as u32, &self.list_pixels, Some(glass));
        }
        self.list = None;
        self.popover_panel = Some(geom.layer);
        self.translation.card_geom = Some(geom);
        self.damage.mark(Damage::Clean);
        true
    }
}
