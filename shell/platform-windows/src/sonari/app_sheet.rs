//! The sheet that makes an app of the site in front: its icon, its name, its address and whose login
//! it uses. What the site says of itself comes while the sheet is up, and takes the place of what was
//! guessed, never of what the user wrote or chose. The question itself is one of `dialog.rs`; how it
//! is asked and answered is in `sheets.rs`.

use std::rc::Rc;

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use mako_ui::widgets::text_field::{TextField, TextInputLook, draw_text_input};
use serde_json::Value;
use shell_core::i18n::fill;
use shell_core::sonari::profiles;
use shell_core::sonari::web_apps::{self, Login, Offer, WebApp, name_of_page, scope_holds, whole_site};
use shell_core::{IconBitmap, SonariStrings};
use shell_ui::{AnchorPlacement, GlassMenuIcon};

use super::dialog::{Answer, Ask, AskKind, Geom, Part, Sheet, Words, wrap};
use super::extensions_ui::Pick;
use super::menus::{Action, Builder};
use super::prefs_form::written_palette;
use super::prefs_list::button_ink;
use super::prefs_lists::profile_name;
use super::scene::Scene;
use super::together::{AppAsked, Opening, Order};
use super::{Damage, SonariApp, app_icon, app_identity};
use crate::app_window::MakoAppWindow;

/// The sheet with the shortest words, what is around what is on it, its icon and its controls, in
/// DIPs.
const WIDTH: f32 = 440.0;
const PAD: f32 = 22.0;
const ICON: f32 = 72.0;
const FIELD_W: f32 = 280.0;
const CONTROL_H: f32 = 24.0;
const ROW: f32 = 34.0;
const BUTTON_LEAST: f32 = 84.0;
const SMALL: f32 = 11.0;
/// From the names of the rows to what they name.
const AXIS: f32 = 8.0;

/// The app being made, as it is on the sheet so far; its name and its address are in the fields.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct NewApp {
    /// The page it is made of.
    pub page: String,
    /// What the fields were given, to be told from what the user wrote in them.
    pub name: String,
    pub start: String,
    pub offer: Offer,
    /// Whose logins there are to choose from, as each is said, and the one chosen.
    pub logins: Vec<(Login, String)>,
    pub login: usize,
    /// The site's icon, as the app has it, and the one the user chose.
    pub icon: Rc<IconBitmap>,
    pub chosen: Option<Rc<IconBitmap>>,
    /// How many of the site's pictures were asked for.
    pub tried: usize,
}

impl NewApp {
    /// What Tab goes through between the fields and the buttons.
    pub(super) fn stops(&self) -> Vec<Part> {
        vec![Part::Login, self.icon_part()]
    }

    /// What the button under the icon does.
    fn icon_part(&self) -> Part {
        if self.chosen.is_some() { Part::SitePicture } else { Part::Picture }
    }

    fn shown(&self) -> &IconBitmap {
        self.chosen.as_ref().unwrap_or(&self.icon)
    }

    /// Where the app opens and what it holds, `address` being what its field has. None when that is no
    /// address of a site.
    fn place(&self, address: &str) -> Option<(String, String)> {
        if address == self.start
            && let Some((start, scope)) = self.offer.place(&self.page)
            && start == address
        {
            return Some((start, scope));
        }
        let whole = whole_site(address)?;
        let scope = self.offer.scope.clone().filter(|scope| scope_holds(scope, address));
        Some((address.to_string(), scope.unwrap_or(whole)))
    }

    /// The picture of the site's to ask for next.
    fn next_icon(&mut self) -> Option<String> {
        let url = self.offer.best_icons().get(self.tried)?.url.clone();
        self.tried += 1;
        Some(url)
    }
}

/// `typed` as the address of a site, which may have been written with no `https://`.
fn whole_address(typed: &str) -> Option<String> {
    let typed = typed.trim();
    let url = if typed.contains("://") { typed.to_string() } else { shell_core::sonari::is_address(typed).then(|| shell_core::sonari::resolve_input(typed)).flatten()? };
    whole_site(&url).map(|_| url)
}

/// Which field still has to be filled in.
pub(super) fn missing(name: &str, address: &str) -> Option<usize> {
    if web_apps::tidy_name(name).is_none() {
        return Some(0);
    }
    whole_address(address).is_none().then_some(1)
}

fn names(t: &SonariStrings) -> [String; 3] {
    [t.app_name, t.app_address, t.app_login].map(|name| fill(t.form_label, &[&name]))
}

fn login_text(t: &'static SonariStrings, login: &Login) -> &'static str {
    match login {
        Login::Own => t.app_login_own_text,
        Login::Profile(_) => t.app_login_same_text,
    }
}

/// Lays the sheet out over a page of `page_w` by `page_h` pixels.
pub(super) fn geometry(text: &mut TextEngine, words: &Words, new: &NewApp, t: &'static SonariStrings, (page_w, page_h): (f32, f32), s: f32) -> Geom {
    let px = |v: f32| (v * s).round();
    let (title_px, body, small) = (px(Typography::CARD_TITLE), px(Typography::BODY), px(SMALL));
    let edge = px(12.0);
    let wide = |text: &mut TextEngine, said: &str, size: f32| text.measure_width(said, FontFace::Regular, size).ceil();
    let longest = names(t).iter().map(|name| wide(text, name, body)).fold(0.0, f32::max);
    let start = px(PAD) + longest.max(px(ICON)) + px(AXIS);
    // The one on the icon and the two that end it stand in a row, each with room for its words.
    let mut button_w = |caption: &str| px(BUTTON_LEAST).max(wide(text, caption, body) + px(24.0));
    let choice = if new.chosen.is_some() { t.app_site_icon } else { t.app_choose_icon };
    let (primary_w, secondary_w) = (button_w(words.primary), button_w(words.secondary));
    // As wide for either choice: it is not to change as an icon is chosen.
    let choice_least = button_w(t.app_site_icon).max(button_w(t.app_choose_icon));
    let foot_w = px(PAD) * 2.0 + choice_least + secondary_w + primary_w + px(10.0) * 2.0;
    let choice_w = button_w(choice);
    let width = px(WIDTH).max(start + px(FIELD_W) + px(PAD)).max(foot_w).min(page_w - edge * 2.0);
    let inner = width - start - px(PAD);
    let beside = px(PAD + ICON + 16.0);
    let title = wrap(&words.title, width - beside - px(PAD), 2, &mut |t| text.measure_width(t, FontFace::Semibold, title_px));
    let message = wrap(&words.message, width - beside - px(PAD), 4, &mut |t| text.measure_width(t, FontFace::Regular, small));
    // The room of the longer of the two, so that nothing moves as one is chosen.
    let note = [Login::Own, Login::Profile(String::new())].map(|login| wrap(login_text(t, &login), inner, 4, &mut |t| text.measure_width(t, FontFace::Regular, small)).len());
    let (title_h, small_h) = ((title_px * 1.4).round(), (small * 1.4).round());
    let head = (title_h * title.len() as f32 + px(4.0) + small_h * message.len() as f32).max(px(ICON));
    let rows = px(PAD) + head + px(18.0);
    let notes = small_h * note.into_iter().max().unwrap_or(1) as f32;
    let foot = rows + px(ROW) * 2.0 + px(CONTROL_H + 6.0) + notes + px(20.0);
    let height = foot + px(CONTROL_H) + px(PAD - 2.0);
    let x = ((page_w - width) * 0.5).round();
    let y = ((page_h - height) * 0.3).round().max(edge.min(px(8.0)));

    let mut geom = Geom { panel: RectF::new(x, y, width, height), icon: Some(RectF::new(x + px(PAD), y + px(PAD), px(ICON), px(ICON))), ..Geom::default() };
    // In the middle beside the icon, when it is the taller.
    let words_h = title_h * title.len() as f32 + px(4.0) + small_h * message.len() as f32;
    let mut cursor = y + px(PAD) + ((head - words_h) * 0.5).round();
    for line in title {
        geom.title.push((line, RectF::new(x + beside, cursor, width - beside - px(PAD), title_h)));
        cursor += title_h;
    }
    cursor += px(4.0);
    for line in message {
        geom.message.push((line, RectF::new(x + beside, cursor, width - beside - px(PAD), small_h)));
        cursor += small_h;
    }
    let row = |n: f32| y + rows + px(ROW) * n;
    for n in 0..3 {
        geom.labels.push(RectF::new(x + px(PAD), row(n as f32), start - px(PAD + AXIS), px(CONTROL_H)));
    }
    for n in 0..2 {
        geom.fields.push(RectF::new(x + start, row(n as f32), inner, px(CONTROL_H)));
    }
    let login = RectF::new(x + start, row(2.0), inner, px(CONTROL_H));
    geom.parts.push((Part::Login, login));
    geom.parts.push((Part::Picture, RectF::new(x + px(PAD), y + px(PAD), px(ICON), px(ICON))));

    let button = |x: f32, wide: f32| RectF::new(x, y + foot, wide, px(CONTROL_H));
    geom.primary = button(x + width - px(PAD) - primary_w, primary_w);
    let secondary = button(geom.primary.x - px(10.0) - secondary_w, secondary_w);
    geom.secondary = Some(secondary);
    // Narrower only in a window with no room for all three.
    let choose = button(x + px(PAD), choice_w.min(secondary.x - px(10.0) - (x + px(PAD))));
    geom.parts.push((new.icon_part(), choose));
    geom
}

impl Scene {
    /// Draws what is on the sheet. The veil and the glass are its layer's.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_new_app(&mut self, canvas: &mut Canvas<'_>, words: &Words, sheet: &Sheet, geom: &Geom, t: &'static SonariStrings, palette: &Palette, s: f32) {
        let AskKind::App(new) = &sheet.ask.kind else {
            return;
        };
        let (body, small) = ((Typography::BODY * s).round(), (SMALL * s).round());
        let ink = with_alpha(palette.primary, 0.92);
        let soft = with_alpha(palette.primary, 0.62);
        if let Some(rect) = geom.icon {
            let over = sheet.hover == Some(Part::Picture);
            canvas.blit_bitmap(new.shown(), rect, if over && sheet.pressed == Some(Part::Picture) { 0.75 } else { 1.0 });
        }
        for (line, rect) in &geom.title {
            self.text.draw_text_in_rect(canvas, line, *rect, FontFace::Semibold, (Typography::CARD_TITLE * s).round(), palette.primary);
        }
        for (line, rect) in &geom.message {
            self.text.draw_text_in_rect(canvas, line, *rect, FontFace::Regular, small, soft);
        }
        for (name, rect) in names(t).iter().zip(&geom.labels) {
            self.text.draw_text_right(canvas, name, *rect, FontFace::Regular, body, ink);
        }
        for (n, (field, rect)) in sheet.fields.iter().zip(&geom.fields).enumerate() {
            let focused = sheet.focus == Some(Part::Field(n));
            let look = TextInputLook { focused, invalid: n == 1 && !focused && sheet.missing() == Some(1), radius_dip: 6.0, ..TextInputLook::default() };
            draw_text_input(canvas, &mut self.text, *rect, field, "", look, &written_palette(palette), s);
        }
        let radius = (6.0 * s).round();
        for &(part, rect) in &geom.parts {
            let over = sheet.hover == Some(part);
            let held = over && sheet.pressed == Some(part);
            match part {
                Part::Login => {
                    let (login, caption) = &new.logins[new.login.min(new.logins.len() - 1)];
                    self.draw_popup(canvas, rect, caption, false, false, over, held, palette, s);
                    let line_h = (small * 1.4).round();
                    let note = wrap(login_text(t, login), rect.width, 4, &mut |t| self.text.measure_width(t, FontFace::Regular, small));
                    for (n, line) in note.iter().enumerate() {
                        let at = RectF::new(rect.x, rect.bottom() + (6.0 * s).round() + line_h * n as f32, rect.width, line_h);
                        self.text.draw_text_in_rect(canvas, line, at, FontFace::Regular, small, soft);
                    }
                }
                // The icon itself, drawn above.
                Part::Picture if Some(rect) == geom.icon => continue,
                Part::Picture | Part::SitePicture => {
                    let caption = if part == Part::SitePicture { t.app_site_icon } else { t.app_choose_icon };
                    let (fill, ink) = button_ink(palette, false, false, over, held);
                    canvas.fill_rounded_rect(rect, radius, fill);
                    self.text.draw_text_centered(canvas, caption, rect, FontFace::Regular, body, ink);
                }
                _ => {}
            }
            if sheet.focus == Some(part) {
                canvas.focus_ring(rect, radius, with_alpha(palette.blue, 0.6), s);
            }
        }
        for (part, rect, caption) in [(Part::Secondary, geom.secondary, words.secondary), (Part::Primary, Some(geom.primary), words.primary)] {
            let Some(rect) = rect else {
                continue;
            };
            let off = part == Part::Primary && sheet.missing().is_some();
            let over = sheet.hover == Some(part) && !off;
            let (fill, ink) = button_ink(palette, part == Part::Primary && !off, off, over, over && sheet.pressed == Some(part));
            canvas.fill_rounded_rect(rect, radius, fill);
            self.text.draw_text_centered(canvas, caption, rect, FontFace::Regular, body, ink);
            if sheet.focus == Some(part) {
                canvas.focus_ring(rect, radius, with_alpha(palette.blue, 0.6), s);
            }
        }
    }

    /// How much ink the first letter of `name` has at each pixel of an icon.
    pub(super) fn letter_of(&mut self, name: &str) -> Vec<u8> {
        let side = app_icon::SIDE as usize;
        let letter: String = name.chars().find(|c| c.is_alphanumeric()).map_or_else(|| "•".to_string(), |c| c.to_uppercase().collect());
        let mut pixels = vec![0u32; side * side];
        let whole = RectF::new(0.0, 0.0, side as f32, side as f32);
        self.text.draw_text_centered(&mut Canvas::new(&mut pixels, side, side), &letter, whole, FontFace::Semibold, side as f32 * 0.56, 0xFF_FFFFFF);
        pixels.into_iter().map(|pixel| (pixel >> 24) as u8).collect()
    }
}

/// The colour of an icon with a letter, when its site has none that a white letter is read on.
const PLATE: u32 = 0xFF_3478F6;

impl SonariApp {
    /// Asks what the app of the page in front is to be like.
    pub(super) fn ask_for_app(&mut self, window: &mut MakoAppWindow) {
        let Some((tab, page, title)) = self.tabs.active().filter(|tab| whole_site(&tab.url).is_some()).map(|tab| (tab.id, tab.url.clone(), tab.title.clone())) else {
            return;
        };
        let t = self.strings();
        self.sheets.retain(|sheet| !matches!(sheet.ask.kind, AskKind::App(_)));
        let ask = |kind, origin: String, message| Ask { request: 0, tab, url: page.clone(), origin, kind, message };
        self.damage.mark(Damage::Full);
        if !self.shared.common.apps.has_room() {
            return self.ask(window, ask(AskKind::Help, t.app_sheet_title.to_string(), fill(t.app_too_many, &[&web_apps::MOST])));
        }
        let name = name_of_page(&title, &page);
        let logins = self.logins();
        // One that is already an app with this login is made again for another account.
        let there = self.apps_here().iter().flatten().any(|app| app.login == logins[0].0);
        let login = if there || self.private { logins.len() - 1 } else { 0 };
        let icon = Rc::new(self.first_icon(tab, &name));
        let new = NewApp { page: page.clone(), name, start: page.clone(), offer: Offer::default(), logins, login, icon, chosen: None, tried: 0 };
        self.ask(window, ask(AskKind::App(Box::new(new)), String::new(), String::new()));
        self.web.ask_offer(tab);
    }

    /// Whose logins an app may use: this profile's, the others', or its own.
    fn logins(&self) -> Vec<(Login, String)> {
        let t = self.strings();
        let all = &self.settings().profiles;
        let several = all.all().count() > 1;
        let own = all.all().find(|p| p.id == self.profile).or_else(|| all.all().next());
        let others = all.all().filter(|p| own.is_none_or(|own| own.id != p.id));
        let said = |p: &profiles::Profile| if several { fill(t.app_login_of, &[&profile_name(p, t)]) } else { t.app_login_same.to_string() };
        let mut logins: Vec<(Login, String)> = own.into_iter().chain(others).map(|p| (Login::Profile(p.id.clone()), said(p))).collect();
        logins.push((Login::Own, t.app_login_own.to_string()));
        logins
    }

    /// The icon until the site's comes: that of its tab, or the first letter of its name.
    fn first_icon(&mut self, tab: u64, name: &str) -> IconBitmap {
        if let Some(icon) = self.icons.get(&tab).filter(|icon| icon.width >= 32) {
            return app_icon::made(icon, false, app_icon::SIDE);
        }
        self.letter_icon(self.tints.get(&tab).copied(), name)
    }

    fn letter_icon(&mut self, color: Option<u32>, name: &str) -> IconBitmap {
        let light = |argb: u32| (0..3).map(|n| ((argb >> (n * 8)) & 255) * [11, 59, 30][n as usize]).sum::<u32>() / 100;
        let color = color.filter(|&argb| light(argb) < 170).unwrap_or(PLATE);
        app_icon::lettered(color | 0xFF00_0000, &self.scene.letter_of(name), app_icon::SIDE)
    }

    /// The app being made on tab `tab`'s sheet.
    fn sheet_of_app(&mut self, tab: u64) -> Option<&mut Sheet> {
        self.sheets.iter_mut().find(|sheet| sheet.ask.tab == tab && matches!(sheet.ask.kind, AskKind::App(_)))
    }

    /// What the page of tab `tab` says of itself came.
    pub(super) fn offer_came(&mut self, tab: u64, head: &str, manifest: &str) {
        let Some(sheet) = self.sheet_of_app(tab) else {
            return;
        };
        let AskKind::App(new) = &mut sheet.ask.kind else {
            return;
        };
        let said: Value = serde_json::from_str(manifest).unwrap_or_default();
        let part = |name: &str| said.get(name).and_then(Value::as_str).filter(|text| !text.is_empty());
        let offer = part("data").zip(part("url")).and_then(|(json, at)| Offer::from_manifest(json, at, &new.page)).unwrap_or_default();
        new.offer = offer.with_head(head);
        let name = new.offer.name.as_deref().and_then(web_apps::tidy_name);
        let start = new.offer.place(&new.page).map(|(start, _)| start);
        let guessed = [(name, &mut new.name, web_apps::LONGEST), (start, &mut new.start, 2000)];
        for (field, (said, guess, most)) in sheet.fields.iter_mut().zip(guessed) {
            // What the user wrote stays.
            if let Some(said) = said.filter(|_| field.text() == *guess) {
                *field = TextField::new(&said, most);
                *guess = said;
            }
        }
        if sheet.focus == Some(Part::Field(0)) {
            sheet.fields[0].select_all();
        }
        self.list_dirty = true;
        self.mark_chrome();
        self.ask_next_icon(tab);
    }

    fn ask_next_icon(&mut self, tab: u64) {
        let next = self.sheet_of_app(tab).and_then(|sheet| match &mut sheet.ask.kind {
            AskKind::App(new) => new.next_icon(),
            _ => None,
        });
        if let Some(url) = next {
            self.web.get_icon(tab, &url);
        }
    }

    /// One of the site's pictures came, or could not: the next one then.
    pub(super) fn offer_icon_came(&mut self, tab: u64, url: &str, bytes: Option<Vec<u8>>) {
        let picture = bytes.and_then(|bytes| crate::custom_icons::read_picture(&bytes)).filter(|picture| picture.width >= 16);
        let Some(AskKind::App(new)) = self.sheet_of_app(tab).map(|sheet| &mut sheet.ask.kind) else {
            return;
        };
        let Some(picture) = picture else {
            return self.ask_next_icon(tab);
        };
        let fills = new.offer.icons.iter().any(|icon| icon.url == url && icon.fills);
        new.icon = Rc::new(app_icon::made(&picture, fills, app_icon::SIDE));
        self.list_dirty = true;
        self.mark_chrome();
    }

    /// `part` of the sheet that makes an app was used.
    pub(super) fn use_app_part(&mut self, n: usize, part: Part) {
        self.list_dirty = true;
        self.mark_chrome();
        let Some(AskKind::App(new)) = self.sheets.get_mut(n).map(|sheet| &mut sheet.ask.kind) else {
            return;
        };
        match part {
            Part::Picture => self.pending_pick = Some(Pick::AppIcon),
            Part::SitePicture => {
                new.chosen = None;
                self.sheets[n].focus = Some(Part::Picture);
            }
            Part::Login => {
                let mut menu = Builder::default();
                let (chosen, last) = (new.login, new.logins.len() - 1);
                for (n, (_, name)) in new.logins.iter().enumerate() {
                    if n == last {
                        menu.separator();
                    }
                    menu.item_with(name, GlassMenuIcon::None, None, Action::SheetLogin(n), n == chosen, true);
                }
                if let Some(rect) = self.sheet_rect(Part::Login) {
                    self.pending_menu = Some(menu.pending(super::prefs_press::over(rect, chosen, false, self.scale), AnchorPlacement::Over));
                }
            }
            _ => {}
        }
    }

    /// Row `n` of the menu of the logins.
    pub(super) fn pick_sheet_login(&mut self, n: usize) {
        if let Some(at) = self.front_sheet()
            && let AskKind::App(new) = &mut self.sheets[at].ask.kind
        {
            new.login = n.min(new.logins.len() - 1);
        }
        self.list_dirty = true;
        self.mark_chrome();
    }

    /// A picture was chosen for the icon of the app being made, or of the one the settings show.
    pub(super) fn app_icon_chosen(&mut self, path: &str) {
        let Some(picture) = std::fs::read(path).ok().and_then(|bytes| crate::custom_icons::read_picture(&bytes)) else {
            return;
        };
        let made = app_icon::made(&picture, false, app_icon::SIDE);
        if self.is_settings() {
            return self.app_icon_picked(&made);
        }
        if let Some(at) = self.front_sheet()
            && let AskKind::App(new) = &mut self.sheets[at].ask.kind
        {
            new.chosen = Some(Rc::new(made));
        }
        self.list_dirty = true;
        self.mark_chrome();
    }

    /// Yes makes the app and opens it, in the place of its tab when it is signed in as here.
    pub(super) fn app_answered(&mut self, window: &mut MakoAppWindow, tab: u64, new: &NewApp, answer: &Answer) {
        self.damage.mark(Damage::Full);
        let Answer::Named { name, address } = answer else {
            return;
        };
        let Some((start, scope)) = whole_address(address).and_then(|url| new.place(&url)) else {
            return;
        };
        let (login, _) = &new.logins[new.login.min(new.logins.len() - 1)];
        let apps = &self.shared.common.apps;
        let app = WebApp {
            name: apps.free_name(name),
            url: start,
            scope,
            login: login.clone(),
            color: new.offer.color.or_else(|| self.tints.get(&tab).copied()),
            shortcuts: new.offer.shortcuts.clone(),
            own_icon: new.chosen.is_some(),
            ..WebApp::default()
        };
        let Some(app) = apps.add(app) else {
            return;
        };
        app_identity::keep_icon(&app.id, new.shown());
        app_identity::keep_site_icon(&app.id, &new.icon);
        let here = !self.private && app.login == Login::Profile(self.profile.clone());
        let at = Some(new.page.clone()).filter(|page| here && app.holds(page));
        // Windows hears of it first: its window opens with its own icon.
        self.shared.order(Order::AppChanged { id: app.id.clone(), was: None });
        if at.is_some() && self.tabs.len() > 1 {
            self.close_tab(window, tab);
        }
        self.shared.order(Order::Open(Opening { app: Some(AppAsked { url: at, ..AppAsked::new(&app.id) }), ..Opening::default() }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::Language;
    use shell_core::i18n::sonari_strings_in;
    use std::time::Instant;

    fn new(t: &SonariStrings) -> NewApp {
        let icon = Rc::new(IconBitmap::new(1, 1, vec![0xFF_FF0000]));
        let page = "https://chat.example/inbox".to_string();
        let logins = vec![(Login::Profile("p0".into()), t.app_login_same.to_string()), (Login::Own, t.app_login_own.to_string())];
        NewApp { start: page.clone(), page, name: "Chat".into(), offer: Offer::default(), logins, login: 0, icon, chosen: None, tried: 0 }
    }

    fn sheet(new: NewApp) -> Sheet {
        let ask = Ask { request: 0, tab: 1, url: String::new(), origin: String::new(), kind: AskKind::App(Box::new(new)), message: String::new() };
        Sheet::new(ask, Instant::now())
    }

    /// The sheet as it opens, and filled in, in both looks and at the other scales:
    /// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows --lib sonari_new_app_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNGs to look at"]
    fn sonari_new_app_snapshot() {
        use crate::finder_fonts::Win32FontSource;
        use shell_ports::FontSourcePort;
        let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
        for (name, lang, dark, out, s) in [
            ("dark", Language::PtBr, true, false, 1.0f32),
            ("light", Language::PtBr, false, false, 1.0),
            ("out-dark", Language::PtBr, true, true, 1.0),
            ("out-light", Language::PtBr, false, true, 1.0),
            ("de", Language::DeDe, false, false, 1.0),
            ("fr", Language::FrFr, true, true, 1.0),
            ("light-150", Language::EnUs, false, false, 1.5),
            ("dark-300", Language::PtBr, true, false, 3.0),
        ] {
            let t = sonari_strings_in(lang);
            let mut made = new(t);
            let green = IconBitmap::new(64, 64, vec![0xFF_34C759; 64 * 64]);
            made.icon = Rc::new(super::super::app_icon::made(&green, true, 256));
            if out {
                let own = IconBitmap::new(64, 64, vec![0xFF_AF52DE; 64 * 64]);
                (made.login, made.chosen) = (1, Some(Rc::new(super::super::app_icon::made(&own, true, 256))));
            }
            let mut sheet = sheet(made);
            if out {
                sheet.fields[0] = TextField::new("Conversas do trabalho", 40);
                sheet.focus = Some(Part::Login);
            }
            let (w, h) = ((900.0 * s) as usize, (560.0 * s) as usize);
            let palette = Palette::from_appearance(&shell_core::Appearance::default(), dark);
            let mut px = vec![palette.background | 0xFF00_0000; w * h];
            let words = super::super::dialog::words(t, &sheet.ask);
            let AskKind::App(new) = &sheet.ask.kind else { unreachable!() };
            let geom = geometry(&mut scene.text, &words, new, t, (w as f32, h as f32), s);
            let mut canvas = Canvas::new(&mut px, w, h);
            canvas.fill_rect(RectF::new(0.0, 0.0, w as f32, h as f32), super::super::dialog::veil(&sheet));
            canvas.fill_rounded_rect(geom.panel, super::super::dialog::panel_radius(&sheet, s), if dark { 0xFF_2B2B2D } else { 0xFF_FFFFFF });
            scene.draw_new_app(&mut canvas, &words, &sheet, &geom, t, &palette, s);
            let rgb: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
            std::fs::write(dir.join(format!("newapp-{name}.png")), crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
        }
    }

    #[test]
    fn it_is_made_with_a_name_and_an_address() {
        let t = sonari_strings_in(Language::EnUs);
        let mut s = sheet(new(t));
        assert_eq!(s.enter(), Some(Answer::Named { name: "Chat".into(), address: "https://chat.example/inbox".into() }));
        s.fields[0] = TextField::new("  ", 40);
        assert_eq!((s.missing(), s.enter()), (Some(0), None));
        s.fields[0] = TextField::new("Work", 40);
        for (address, missing) in [("chat.example", None), ("two words", Some(1)), ("file:///c:/a.html", Some(1)), ("sonari://settings", Some(1)), ("http://localhost:81/a", None)] {
            s.fields[1] = TextField::new(address, 2000);
            assert_eq!(s.missing(), missing, "{address}");
        }
    }

    #[test]
    fn tab_goes_through_all_of_it() {
        let t = sonari_strings_in(Language::EnUs);
        let mut s = sheet(new(t));
        let mut seen = vec![s.focus.unwrap()];
        for _ in 0..5 {
            s.cycle(false);
            seen.push(s.focus.unwrap());
        }
        assert_eq!(seen, [Part::Field(0), Part::Field(1), Part::Login, Part::Picture, Part::Secondary, Part::Primary]);
        assert!(Part::Login.is_choice() && Part::Picture.is_choice() && Part::SitePicture.is_choice());
    }

    #[test]
    fn an_app_holds_what_its_site_says_or_all_of_it() {
        let t = sonari_strings_in(Language::EnUs);
        let mut new = new(t);
        let page = new.page.clone();
        assert_eq!(new.place(&page), Some((page.clone(), whole_site(&page).unwrap())));
        new.offer = Offer::from_manifest(r#"{"start_url":"/app/","scope":"/","name":"C"}"#, "https://chat.example/m.json", &page).unwrap();
        new.start = "https://chat.example/app/".into();
        let start = new.start.clone();
        assert_eq!(new.place(&start), Some((start, "https://chat.example/".into())));
        // Another address is where it opens, and its own site's.
        assert_eq!(new.place("https://other.example/x").unwrap().1, whole_site("https://other.example/x").unwrap());
    }

    #[test]
    fn nothing_on_it_is_cut_or_over_another_in_any_language() {
        use crate::finder_fonts::Win32FontSource;
        use shell_ports::FontSourcePort;
        let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
        for lang in Language::ALL {
            let t = sonari_strings_in(lang);
            for chosen in [false, true] {
                for s in [1.0f32, 1.25, 1.5, 2.0] {
                    let mut new = new(t);
                    new.chosen = chosen.then(|| Rc::clone(&new.icon));
                    let sheet = sheet(new.clone());
                    let words = super::super::dialog::words(t, &sheet.ask);
                    let (w, h) = (900.0 * s, 560.0 * s);
                    let g = geometry(&mut scene.text, &words, &new, t, (w, h), s);
                    let (wide, high) = (w as usize, h as usize);
                    scene.text.watch_cut();
                    let palette = Palette::from_appearance(&shell_core::Appearance::default(), false);
                    scene.draw_new_app(&mut Canvas::new(&mut vec![0; wide * high], wide, high), &words, &sheet, &g, t, &palette, s);
                    assert_eq!(scene.text.take_cut(), Vec::<String>::new(), "{lang:?} {s}");
                    let text = &mut scene.text;
                    assert!(g.panel.y >= 0.0 && g.panel.bottom() < h && g.panel.x > 0.0, "{lang:?} {s} {:?}", g.panel);
                    let mut all: Vec<(Part, RectF)> = g.parts.iter().copied().chain([(Part::Field(0), g.fields[0]), (Part::Field(1), g.fields[1]), (Part::Primary, g.primary), (Part::Secondary, g.secondary.unwrap())]).collect();
                    all.extend(g.message.iter().chain(&g.title).map(|(_, rect)| (Part::Check, *rect)));
                    for (n, &(part, a)) in all.iter().enumerate() {
                        assert!(a.x > g.panel.x && a.right() <= g.panel.right() - 20.0 * s && a.y > g.panel.y && a.bottom() < g.panel.bottom(), "{lang:?} {s} {part:?} {a:?} in {:?}", g.panel);
                        for &(other, b) in &all[n + 1..] {
                            let apart = a.right() <= b.x || b.right() <= a.x || a.bottom() <= b.y || b.bottom() <= a.y;
                            assert!(apart, "{lang:?} {s} {part:?} over {other:?}");
                        }
                    }
                    let caption = if chosen { t.app_site_icon } else { t.app_choose_icon };
                    let button = g.parts.iter().find(|(p, r)| *p == new.icon_part() && Some(*r) != g.icon).unwrap().1;
                    let body = (Typography::BODY * s).round();
                    assert!(text.measure_width(caption, FontFace::Regular, body) <= button.width - 20.0 * s, "{lang:?} {caption} is cut");
                    for (name, rect) in names(t).iter().zip(&g.labels) {
                        assert!(text.measure_width(name, FontFace::Regular, body) <= rect.width + 1.0, "{lang:?} {name}");
                    }
                }
            }
        }
    }
}
