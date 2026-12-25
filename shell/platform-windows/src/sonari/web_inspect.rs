//! The Web Inspectors of a window's pages: one for each page that is inspected, kept apart from the
//! tabs' own. Each stays with its page: hidden with it, moved with it, closed with it.

use shell_core::i18n::Language;
use shell_core::sonari::inspector::{InspectorPlace, InspectorSide};

use super::*;
use crate::sonari::inspector::apart::{self, Apart, Look, NearWindow, Told};
use crate::sonari::inspector::{Ask as Asks, ORIGIN, PAGE, PROFILE, Said as Heard, Show, page_of, post, serve, tab_of};

/// An inspector going to another window with the page it is about.
pub(super) struct Moving(Inspector);

impl Moving {
    /// No window takes it in.
    pub(super) fn end(mut self) {
        if let Some(page) = self.0.page.take() {
            Web::release(page);
        }
    }
}

impl Web {
    /// Hears `note` when it is of an inspector. Returns it when it is not.
    pub(super) fn inspector_note(&mut self, note: Note, out: &mut Vec<Note>) -> Option<Note> {
        match note {
            Note::InspectorSaid { id, message } => self.inspector_said(id, &message, out),
            Note::InspectorTold { id, told } => self.inspector_told(id, told, out),
            Note::InspectorGone { id } => {
                self.close_inspector(id);
            }
            // In this window, the keyboard is in a page as far as the bar is concerned.
            Note::InspectorFocused { id } => {
                if self.front == Some(id) && self.inspectors.get(&id).is_some_and(|inspector| inspector.window.is_none()) {
                    out.push(Note::Focused { id });
                }
            }
            Note::Failed { id } => self.page_failed(id, out),
            note => return Some(note),
        }
        None
    }

    /// Page `id` could not be made.
    pub(super) fn page_failed(&mut self, id: u64, out: &mut Vec<Note>) {
        match tab_of(id) {
            Some(tab) => {
                self.close_inspector(tab);
            }
            None => out.push(Note::Failed { id }),
        }
    }

    /// The pages of the inspectors that are in this window.
    pub(super) fn docked(&self) -> impl Iterator<Item = &Page> {
        self.inspectors.values().filter(|inspector| inspector.window.is_none()).filter_map(|inspector| inspector.page.as_ref())
    }

    /// Puts the inspectors of this window by their pages, seen with them.
    pub(super) fn place_inspectors(&self) {
        let front = self.inspector_bounds().filter(|_| self.visible());
        for (&id, inspector) in self.inspectors.iter().filter(|(_, inspector)| inspector.window.is_none()) {
            let seen = front.is_some_and(|(ui, _)| ui == page_of(id));
            if let Some(page) = &inspector.page {
                page.put(self.part_of(page_of(id)), seen, seen && self.covered.is_none(), self.sliding);
            }
        }
    }

    /// Opens the Web Inspector on page `id`, or closes it when it is there already.
    pub(in crate::sonari) fn toggle_inspector(&mut self, id: u64) {
        if !self.close_inspector(id) {
            self.inspect(id, None);
        }
    }

    /// Opens the Web Inspector on page `id`, or brings forward the one it has, to show `then`.
    pub(in crate::sonari) fn inspect(&mut self, id: u64, then: Option<Show>) {
        if !self.pages.contains_key(&id) {
            return;
        }
        if let Some(inspector) = self.inspectors.get_mut(&id) {
            if !inspector.ready {
                inspector.then = then.or(inspector.then);
                return;
            }
            if let Some(window) = &inspector.window {
                window.open();
            }
            if let (Some(then), Some(ui)) = (then, self.view(page_of(id))) {
                post(ui, &then.json().to_string());
            }
            return self.focus(page_of(id));
        }
        let (width, height) = self.page_size();
        let side = self.policy.borrow().inspector.opens(width, height);
        self.inspectors.insert(id, Inspector::new(side, then));
        self.begin(page_of(id), Start::Url(PAGE.to_string()));
    }

    /// Opens the engine's own developer tools on page `id`.
    pub(in crate::sonari) fn engine_tools(&self, id: u64) {
        if let Some(view) = self.view(id) {
            // SAFETY: Asks this thread's page.
            let _ = unsafe { view.OpenDevToolsWindow() };
        }
    }

    /// Whether the Web Inspector is about page `id`.
    pub(in crate::sonari) fn is_inspected(&self, id: u64) -> bool {
        self.inspectors.contains_key(&id)
    }

    /// Whether the Web Inspector of page `id` is recording its Timelines.
    pub(in crate::sonari) fn is_recorded(&self, id: u64) -> bool {
        self.inspectors.get(&id).is_some_and(|inspector| inspector.recording)
    }

    /// The size of a page with nothing beside it, in CSS pixels.
    fn page_size(&self) -> (i32, i32) {
        let css = |px: i32| (px as f32 / self.scale.max(0.5)).round() as i32;
        (css(self.bounds.width), css(self.bounds.height))
    }

    /// Closes the Web Inspector of page `id`. False when it had none.
    pub(in crate::sonari) fn close_inspector(&mut self, id: u64) -> bool {
        let Some(mut inspector) = self.inspectors.remove(&id) else {
            return false;
        };
        self.waiting.remove(&page_of(id));
        self.drop_asks(page_of(id));
        // The page of the inspector goes before the window it is in.
        if let Some(page) = inspector.page.take() {
            Self::release(page);
        }
        let had_keyboard = inspector.window.take().is_none_or(|window| window.is_active());
        if let Some(page) = self.pages.get(&id) {
            inspector.let_go(&page.view);
        }
        if self.front == Some(id) {
            self.on_inspector = false;
            self.place();
            if had_keyboard {
                self.focus(id);
            }
        }
        true
    }

    /// The page of the inspector of tab `id` was made.
    pub(super) fn adopt_inspector(&mut self, id: u64, controller: ICoreWebView2Controller, composition: Option<ICoreWebView2CompositionController>) -> windows_core_wv::Result<()> {
        let (Some(environment), true) = (self.environment.clone(), self.inspectors.contains_key(&id)) else {
            return close_unseen(Some(controller));
        };
        // SAFETY: Every call below is on the controller WebView2 just made on this thread.
        let view = unsafe { controller.CoreWebView2() }?;
        let visual = match (&composition, &self.host) {
            (Some(composition), Some(host)) => Some(hang(composition, host)?),
            _ => None,
        };
        if visual.is_some() {
            set_scale(&controller, self.scale);
        }
        let line = Line::new(self.owner());
        self.wire_inspector(id, &line, &controller, composition.as_ref(), &view)?;
        serve(&environment, &view, self.look.map_or_else(Language::default, |look| look.lang))?;
        put_behind(&controller, self.backdrop.get());
        let tell = line.teller();
        let cursor_ask = CursorAsk::new(&view, move |by, said| tell(Note::CursorSaid { id: page_of(id), by, said }));
        // SAFETY: Hidden until its interface is there; then it goes to it.
        unsafe {
            controller.SetIsVisible(false)?;
            view.Navigate(&HSTRING::from(PAGE))?;
        }
        let page = Page {
            line,
            controller,
            composition,
            view,
            visual,
            placed: Cell::new(None),
            cursor: PageCursor::System(32512), // IDC_ARROW
            cursor_hidden: false,
            cursor_ask,
            _log: Vec::new(),
            heard: guard::Heard::default(),
            giver: None,
            reading: Rc::new(Cell::new(Reading::No)),
            bare: Rc::new(Cell::new(true)),
            sheet: None,
            ear: work::Ear::default(),
            frames: media::Frames::default(),
        };
        if let Some(inspector) = self.inspectors.get_mut(&id) {
            inspector.page = Some(page);
        }
        Ok(())
    }

    /// Has what goes on in the inspector's page told: what it says, its menus, keys and end. It is
    /// no site, and none of what sites have is given to it.
    fn wire_inspector(
        &self,
        id: u64,
        line: &Line,
        controller: &ICoreWebView2Controller,
        composition: Option<&ICoreWebView2CompositionController>,
        view: &ICoreWebView2,
    ) -> windows_core_wv::Result<()> {
        let mut token = 0i64;
        // SAFETY: Settings and event registrations on this thread's page; the handlers live as long
        // as it.
        unsafe {
            if let Ok(settings) = view.Settings() {
                let _ = settings.SetAreDevToolsEnabled(false);
                let _ = settings.SetIsStatusBarEnabled(false);
                let _ = settings.SetIsZoomControlEnabled(false);
                let _ = settings.SetAreDefaultScriptDialogsEnabled(false);
                if let Ok(s3) = settings.cast::<ICoreWebView2Settings3>() {
                    // Ctrl+F, Ctrl+R and the like are the inspector's own.
                    let _ = s3.SetAreBrowserAcceleratorKeysEnabled(false);
                }
                if let Ok(s4) = settings.cast::<ICoreWebView2Settings4>() {
                    let _ = s4.SetIsGeneralAutofillEnabled(false);
                    let _ = s4.SetIsPasswordAutosaveEnabled(false);
                }
                if let Ok(s6) = settings.cast::<ICoreWebView2Settings6>() {
                    let _ = s6.SetIsSwipeNavigationEnabled(false);
                }
            }
            view.AddScriptToExecuteOnDocumentCreated(
                &HSTRING::from(SELECT_SCRIPT),
                &webview2_com::AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|_, _| Ok(()))),
            )?;
            let tell = line.teller();
            view.add_WebMessageReceived(
                &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args
                        && read(|out| args.Source(out)).starts_with(ORIGIN)
                    {
                        let message = read(|out| args.WebMessageAsJson(out));
                        // The cursor's own script says when it shows again.
                        tell(match cursor::said(&message) {
                            Some(said) => Note::CursorSaid { id: page_of(id), by: cursor::PAGE_ITSELF, said },
                            None => Note::InspectorSaid { id, message },
                        });
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            if let Ok(view11) = view.cast::<ICoreWebView2_11>() {
                let (asks, tell) = (self.common.asks.clone(), line.teller());
                view11.add_ContextMenuRequested(
                    &ContextMenuRequestedEventHandler::create(Box::new(move |_, args| {
                        let Some(args) = args else {
                            return Ok(());
                        };
                        let Ok(list) = args.MenuItems() else {
                            return Ok(());
                        };
                        let (items, target) = (menu_items(&list, 0), menu_target(&args));
                        if let Ok(deferral) = args.GetDeferral() {
                            let _ = args.SetHandled(true);
                            let request = asks.borrow_mut().keep(page_of(id), Pending::Menu(args, deferral));
                            tell(Note::Inspector { id, ask: Asks::Field { request, items, target: Box::new(target) } });
                        }
                        Ok(())
                    })),
                    &mut token,
                )?;
            }
            let tell = line.teller();
            view.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                    let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                    if let Some(args) = args
                        && args.ProcessFailedKind(&mut kind).is_ok()
                        && kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
                    {
                        tell(Note::InspectorGone { id });
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            let tell = line.teller();
            controller.add_GotFocus(
                &FocusChangedEventHandler::create(Box::new(move |_, _| {
                    tell(Note::InspectorFocused { id });
                    Ok(())
                })),
                &mut token,
            )?;
            let tell = line.teller();
            controller.add_AcceleratorKeyPressed(
                &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else {
                        return Ok(());
                    };
                    let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                    let mut vk = 0u32;
                    if args.KeyEventKind(&mut kind).is_err() || args.VirtualKey(&mut vk).is_err() {
                        return Ok(());
                    }
                    let down = kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN;
                    let (vk, mods) = (vk as u16, modifiers_now());
                    if down && crate::sonari::inspector_claims(vk, mods) {
                        let _ = args.SetHandled(true);
                        tell(Note::Inspector { id, ask: Asks::Key { vk, mods } });
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            if let Some(composition) = composition {
                let tell = line.teller();
                composition.add_CursorChanged(
                    &CursorChangedEventHandler::create(Box::new(move |_, _| {
                        tell(Note::Cursor);
                        Ok(())
                    })),
                    &mut token,
                )?;
            }
        }
        Ok(())
    }

    /// The options of an inspector's page: of a profile of its own, that keeps nothing when what it
    /// is about is private.
    pub(super) fn inspector_options(&self, environment: &ICoreWebView2Environment) -> Option<(ICoreWebView2Environment10, ICoreWebView2ControllerOptions)> {
        let (env, options) = new_options(environment)?;
        // SAFETY: Plain settings on a new options object.
        unsafe {
            options.SetProfileName(&HSTRING::from(PROFILE)).ok()?;
            if self.private {
                options.SetIsInPrivateModeEnabled(true).ok()?;
            }
        }
        Some((env, options))
    }

    /// The inspector of page `id` said something: for the page, or for Sonari.
    pub(super) fn inspector_said(&mut self, id: u64, message: &str, out: &mut Vec<Note>) {
        let (Some(inspector), Some(page)) = (self.inspectors.get(&id), self.pages.get(&id)) else {
            return;
        };
        let Some(said) = inspector.page.as_ref().and_then(|ui| inspector.hear(message, &ui.view, &page.view, &page.heard)) else {
            return;
        };
        match said {
            Heard::Loaded => self.inspector_loaded(id),
            Heard::Close => {
                self.close_inspector(id);
            }
            Heard::Dock(side) => {
                self.dock(id, side);
                let place = {
                    let mut policy = self.policy.borrow_mut();
                    policy.inspector.side = side;
                    policy.inspector
                };
                out.push(Note::Inspector { id, ask: Asks::Placed(place) });
            }
            Heard::Size(size) => {
                if let Some(inspector) = self.inspectors.get_mut(&id) {
                    inspector.sized = true;
                    self.policy.borrow_mut().inspector.sized(inspector.side, size);
                }
                self.place();
            }
            Heard::Zoom(zoom) => self.set_zoom(page_of(id), zoom),
            Heard::Look(theme) => self.light_inspector(id, theme),
            Heard::Title(page) => {
                let title = self.look.map_or(page.clone(), |look| format!("{} \u{2014} {page}", look.name()));
                if let Some(inspector) = self.inspectors.get_mut(&id) {
                    if let Some(window) = &inspector.window {
                        window.set_title(&title);
                    }
                    inspector.title = title;
                }
            }
            Heard::Recording(on) => {
                if let Some(inspector) = self.inspectors.get_mut(&id) {
                    inspector.recording = on;
                }
            }
            Heard::Drag => {
                if let Some(window) = self.inspectors.get(&id).and_then(|inspector| inspector.window.as_ref()) {
                    window.drag();
                }
            }
            Heard::Ask(Asks::Front { page: true }) => {
                self.focus(id);
                out.push(Note::Inspector { id, ask: Asks::Front { page: true } });
            }
            Heard::Ask(Asks::Front { page: false }) => {
                if let Some(window) = self.inspectors.get(&id).and_then(|inspector| inspector.window.as_ref()) {
                    window.open();
                }
                self.focus(page_of(id));
            }
            Heard::Ask(ask) => out.push(Note::Inspector { id, ask }),
        }
    }

    fn inspector_loaded(&mut self, id: u64) {
        let Some(inspector) = self.inspectors.get_mut(&id) else {
            return;
        };
        inspector.ready = true;
        let (side, then) = (inspector.side, inspector.then.take());
        self.dock(id, side);
        if let (Some(then), Some(ui)) = (then, self.view(page_of(id))) {
            post(ui, &then.json().to_string());
        }
        // Asked for by a click in the page: whoever types next, types in the inspector.
        if self.front == Some(id) {
            self.focus(page_of(id));
        }
    }

    /// Light or dark, whatever the page is: as asked in its settings, or as Sonari is.
    fn light_inspector(&mut self, id: u64, theme: ThemeChoice) {
        let own = self.look.map_or(COREWEBVIEW2_PREFERRED_COLOR_SCHEME_AUTO, |look| {
            if look.dark { COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK } else { COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT }
        });
        let scheme = match theme {
            ThemeChoice::Device => own,
            ThemeChoice::Light => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT,
            ThemeChoice::Dark => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK,
        };
        if let Some(inspector) = self.inspectors.get_mut(&id) {
            inspector.theme = theme;
        }
        // SAFETY: A setting of the profile only inspectors are of.
        let _ = unsafe { self.view(page_of(id)).and_then(profile_of).map(|profile| profile.SetPreferredColorScheme(scheme)) };
    }

    /// Puts the inspector of page `id` on `side` of it, or in a window of its own, and tells it so.
    fn dock(&mut self, id: u64, side: InspectorSide) {
        let (width, height) = self.page_size();
        let mut side = if side.fits(width, height) { side } else { InspectorSide::Window };
        if side == InspectorSide::Window && !self.part_inspector(id) {
            // Windows draws no page in a window of ours here.
            side = InspectorSide::Bottom;
        }
        if side != InspectorSide::Window {
            self.bring_inspector_in(id);
        }
        if let Some(inspector) = self.inspectors.get_mut(&id) {
            inspector.side = side;
        }
        self.place();
        if let Some(ui) = self.view(page_of(id)) {
            let accent = self.look.map(|look| look.accent());
            post(ui, &serde_json::json!({"host": true, "dock": side.name(), "docks": InspectorSide::Bottom.fits(width, height), "accent": accent}).to_string());
        }
    }

    /// Gives the inspector of page `id` a window of its own, when it has none. False when it cannot
    /// have one.
    fn part_inspector(&mut self, id: u64) -> bool {
        let (hwnd, look, place) = (self.hwnd, self.look, self.policy.borrow().inspector.window);
        let (Some(look), Some(inspector)) = (look, self.inspectors.get_mut(&id)) else {
            return false;
        };
        if inspector.window.is_some() {
            return true;
        }
        let Some(page) = inspector.page.as_mut() else {
            return false;
        };
        let Some(composition) = page.composition.clone() else {
            return false;
        };
        let tell = page.line.teller();
        let window = Apart::new(place, &near(hwnd), look, if inspector.title.is_empty() { look.name() } else { &inspector.title }, Box::new(move |told| tell(Note::InspectorTold { id, told })));
        let Some((window, host)) = window.and_then(|window| window.host().map(|host| (window, host))) else {
            return false;
        };
        let Ok(visual) = hang(&composition, &host) else {
            return false;
        };
        // SAFETY: This thread's page goes to another window of this thread's.
        if unsafe { page.controller.SetParentWindow(wv_hwnd(window.hwnd())) }.is_err() {
            return false;
        }
        if let Some(before) = page.visual.replace(visual.clone()) {
            unhang(&before);
        }
        page.placed.set(None);
        window.give(page.controller.clone(), composition, visual);
        window.open();
        inspector.window = Some(window);
        self.on_inspector = false;
        true
    }

    /// Takes the inspector of page `id` back from its window to this one.
    fn bring_inspector_in(&mut self, id: u64) {
        let (Some(host), Some(inspector)) = (self.host.clone(), self.inspectors.get_mut(&id)) else {
            return;
        };
        let (Some(window), Some(page)) = (inspector.window.take(), inspector.page.as_mut()) else {
            return;
        };
        window.take();
        if let Some(visual) = page.composition.as_ref().and_then(|composition| hang(composition, &host).ok()) {
            if let Some(before) = page.visual.replace(visual) {
                unhang(&before);
            }
            // SAFETY: This thread's page goes back to its first window.
            let _ = unsafe { page.controller.SetParentWindow(wv_hwnd(self.hwnd)) };
            set_scale(&page.controller, self.scale);
        }
        page.placed.set(None);
        drop(window);
        if self.front == Some(id) {
            // SAFETY: Brings this thread's window to the front, from another of its own.
            let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(self.hwnd) };
            self.focus(page_of(id));
        }
    }

    /// The inspector's own window says something.
    pub(super) fn inspector_told(&mut self, id: u64, told: Told, out: &mut Vec<Note>) {
        match told {
            Told::Close => {
                self.close_inspector(id);
            }
            Told::Moved(at) => {
                let place = {
                    let mut policy = self.policy.borrow_mut();
                    policy.inspector.window = Some(at);
                    policy.inspector
                };
                out.push(Note::Inspector { id, ask: Asks::Placed(place) });
            }
            Told::Key { vk, mods } => {
                if crate::sonari::inspector_claims(vk, mods) {
                    out.push(Note::Inspector { id, ask: Asks::Key { vk, mods } });
                }
            }
            Told::Unseen => {
                if let Some(page) = self.page_mut(page_of(id)).filter(|page| page.cursor_hidden) {
                    page.cursor_ask.ask(&page.view, Instant::now());
                }
            }
        }
    }

    /// The part of the window the inspector of the page in front has, and its page's number.
    pub(super) fn inspector_bounds(&self) -> Option<(u64, Bounds)> {
        let id = self.front?;
        self.inspectors.get(&id).filter(|inspector| inspector.ready && inspector.is_docked())?;
        Some((page_of(id), self.split(id).1))
    }

    /// Cuts where the pages go in the part of page `id` and that of its inspector.
    pub(super) fn split(&self, id: u64) -> (Bounds, Bounds) {
        let all = self.bounds;
        let none = Bounds { y: all.y + all.height, height: 0, ..all };
        let Some(inspector) = self.inspectors.get(&id).filter(|inspector| inspector.ready) else {
            return (all, none);
        };
        let (width, height) = self.page_size();
        let takes = self.policy.borrow().inspector.takes(inspector.side, width, height);
        let own = (takes as f32 * self.scale).round() as i32;
        match inspector.side {
            InspectorSide::Bottom => (Bounds { height: all.height - own, ..all }, Bounds { y: all.y + all.height - own, height: own, ..all }),
            InspectorSide::Right => (Bounds { width: all.width - own, ..all }, Bounds { x: all.x + all.width - own, width: own, ..all }),
            InspectorSide::Left => (Bounds { x: all.x + own, width: all.width - own, ..all }, Bounds { width: own, ..all }),
            InspectorSide::Window => (all, none),
        }
    }

    /// Where page `id` goes: all of it, less what its inspector takes, or its viewport in there.
    pub(super) fn part_of(&self, id: u64) -> Bounds {
        match tab_of(id) {
            Some(tab) => self.split(tab).1,
            None => self.fitted(id, self.split(id).0),
        }
    }

    /// The button let go was on the inspector's edge: how it was left is told, to be remembered.
    pub(super) fn inspector_sized(&mut self) {
        let Some((id, inspector)) = self.front.and_then(|id| Some((id, self.inspectors.get_mut(&id)?))) else {
            return;
        };
        if std::mem::take(&mut inspector.sized) {
            let place: InspectorPlace = self.policy.borrow().inspector;
            self.push(Note::Inspector { id, ask: Asks::Placed(place) });
        }
    }

    /// How the windows of inspectors are dressed from now on.
    pub(in crate::sonari) fn dress_inspectors(&mut self, look: Look) {
        if self.look.replace(look).is_none_or(|was| was.accent != look.accent) {
            for id in self.inspectors.keys() {
                self.tell_inspector(*id, &serde_json::json!({"host": true, "accent": look.accent()}));
            }
        }
        for window in self.inspectors.values().filter_map(|inspector| inspector.window.as_ref()) {
            window.dress(look);
        }
        // The profile is one for them all.
        if let Some((id, theme)) = self.inspectors.iter().find(|(_, inspector)| inspector.page.is_some()).map(|(id, inspector)| (*id, inspector.theme)) {
            self.light_inspector(id, theme);
        }
    }

    /// Where the point `at` of the page of the inspector of `id`, in pixels, is on the screen.
    pub(in crate::sonari) fn inspector_point(&self, id: u64, at: (f32, f32)) -> Option<(i32, i32)> {
        let inspector = self.inspectors.get(&id)?;
        if let Some(window) = &inspector.window {
            return window.to_screen(at);
        }
        let own = self.split(id).1;
        let mut point = windows::Win32::Foundation::POINT { x: own.x + at.0.round() as i32, y: own.y + at.1.round() as i32 };
        // SAFETY: Maps a point of this thread's window to the screen.
        let _ = unsafe { windows::Win32::Graphics::Gdi::ClientToScreen(self.hwnd, &mut point) };
        Some((point.x, point.y))
    }

    /// The part of the window that the page in front has.
    pub(in crate::sonari) fn front_part(&self) -> Option<Bounds> {
        self.front.map(|id| self.part_of(id))
    }

    /// A menu is `open` over the inspector of page `id`: a window of its own goes on looking active.
    pub(in crate::sonari) fn inspector_menu_is(&self, id: u64, open: bool) {
        if let Some(window) = self.inspectors.get(&id).and_then(|inspector| inspector.window.as_ref()) {
            window.menu_is(open);
        }
    }

    /// Forgets what the engine kept of pages to load them faster. What sites keep themselves stays.
    pub(in crate::sonari) fn empty_caches(&self) {
        let profile = self.front.and_then(|id| self.pages.get(&id)).or_else(|| self.pages.values().next()).and_then(|page| profile_of(&page.view));
        if let Some(profile) = profile {
            let done = webview2_com::ClearBrowsingDataCompletedHandler::create(Box::new(|_| Ok(())));
            // SAFETY: Asks the profile of this thread's pages.
            let _ = unsafe { profile.ClearBrowsingData(COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE, &done) };
        }
    }

    /// The window the inspector of page `id` is in, when it is not this one.
    pub(in crate::sonari) fn inspector_window(&self, id: u64) -> Option<HWND> {
        self.inspectors.get(&id)?.window.as_ref().map(Apart::hwnd)
    }

    /// Tells the inspector of page `id` something, as JSON.
    pub(in crate::sonari) fn tell_inspector(&self, id: u64, said: &serde_json::Value) {
        if let Some(ui) = self.view(page_of(id)) {
            post(ui, &said.to_string());
        }
    }

    /// The cursor changed: in the inspectors' own windows too.
    pub(super) fn inspector_cursors(&self) {
        for inspector in self.inspectors.values() {
            if let (Some(window), Some(page)) = (&inspector.window, &inspector.page) {
                window.set_cursor(page.cursor_shape());
            }
        }
    }

    /// Takes the inspector of page `id` with it, out of this window.
    pub(super) fn pack_inspector(&mut self, id: u64) -> Option<Moving> {
        // Still being made here, it does not go: the page goes without.
        if self.inspectors.get(&id)?.page.is_none() {
            self.close_inspector(id);
            return None;
        }
        self.on_inspector &= self.front != Some(id);
        let inspector = self.inspectors.remove(&id)?;
        if inspector.window.is_none()
            && let Some(visual) = inspector.page.as_ref().and_then(|page| page.visual.as_ref())
        {
            unhang(visual);
        }
        Some(Moving(inspector))
    }

    /// Takes in the inspector that came with page `id`.
    pub(super) fn unpack_inspector(&mut self, id: u64, Moving(mut inspector): Moving) {
        let (docked, host, hwnd, scale) = (inspector.window.is_none(), self.host.clone(), self.hwnd, self.scale);
        let Some(page) = inspector.page.as_mut() else {
            return;
        };
        page.line.goes_to(self.owner());
        if docked {
            page.visual = page.composition.as_ref().zip(host.as_ref()).and_then(|(composition, host)| hang(composition, host).ok());
            page.placed.set(None);
            set_scale(&page.controller, scale);
            // SAFETY: This thread's page goes to another window of this thread's.
            let went = unsafe { page.controller.SetParentWindow(wv_hwnd(hwnd)) }.is_ok();
            if !went || page.visual.is_none() && page.composition.is_some() {
                if let Some(page) = inspector.page.take() {
                    Self::release(page);
                }
                if let Some(of) = self.pages.get(&id) {
                    inspector.let_go(&of.view);
                }
                return;
            }
        }
        self.inspectors.insert(id, inspector);
    }

    /// The engine ended, and the inspectors' pages with it.
    pub(super) fn lose_inspectors(&mut self) {
        self.on_inspector = false;
        for (_, mut inspector) in self.inspectors.drain() {
            if let Some(page) = inspector.page.take() {
                Self::release(page);
            }
        }
        apart::sweep();
    }
}

/// The page is drawn at `scale`, as its window is.
fn set_scale(controller: &ICoreWebView2Controller, scale: f32) {
    if let Ok(scaled) = controller.cast::<ICoreWebView2Controller3>() {
        // SAFETY: Tells this thread's page its window's scale.
        unsafe {
            let _ = scaled.SetShouldDetectMonitorScaleChanges(false);
            let _ = scaled.SetRasterizationScale(f64::from(scale));
        }
    }
}

/// What there is to open a window by that of `hwnd`.
fn near(hwnd: HWND) -> NearWindow {
    use shell_core::ScreenRect;
    let mut rect = windows::Win32::Foundation::RECT::default();
    // SAFETY: Reads the place of this thread's window.
    let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &mut rect) };
    let rect = ScreenRect::new(rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top);
    let (cx, cy) = (rect.x + rect.width / 2, rect.y + rect.height / 2);
    let displays = crate::dpi::displays();
    let on = |r: &ScreenRect| cx >= r.x && cx < r.x + r.width && cy >= r.y && cy < r.y + r.height;
    let screens: Vec<ScreenRect> = displays.iter().map(|display| display.metrics.work_area).collect();
    let screen = screens.iter().copied().find(on).or_else(|| screens.first().copied()).unwrap_or(rect);
    // SAFETY: Reads the scale of this thread's window.
    let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd) };
    NearWindow { rect, screen, screens, scale: if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 } }
}
