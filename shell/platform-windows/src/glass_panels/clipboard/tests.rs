use std::cell::{Cell, RefCell};
use std::sync::LazyLock;

use shell_core::{ClipApp, ClipContents};

use super::super::place::Side;
use super::super::tests::{FRAME, desktop_backdrop, render_panel_glass};
use super::*;

/// Noon of today, so a minute ago is never yesterday: what is too old is not kept.
static NOON: LazyLock<i64> = LazyLock::new(|| unix_now().div_euclid(DAY) * DAY + DAY / 2);
const DAY: i64 = 24 * 60 * 60;
const NOBODY: &dyn Fn(ClipAsk) = &|_| {};
thread_local! {
    /// The panels of this test move as they do for the user.
    pub(super) static MOVES: Cell<bool> = const { Cell::new(false) };
}

fn clock() -> Clock {
    Clock { now: *NOON, utc_offset: 0, h24: true }
}

fn text(text: &str) -> ClipContents {
    ClipContents { text: Some(text.into()), ..ClipContents::default() }
}

fn app(name: &str) -> Option<ClipApp> {
    Some(ClipApp { path: format!("Z:\\none\\{name}.exe"), name: name.into() })
}

/// Copies one after another, the last of them just now.
fn copied(texts: &[&str]) -> (Clips, Vec<u64>) {
    let clips = Clips::made_up();
    let at = |i: usize| *NOON - 60 * (texts.len() - 1 - i) as i64;
    let ids = texts.iter().enumerate().map(|(i, one)| clips.copy(text(one), app("Notes"), at(i)));
    let ids = ids.collect();
    (clips, ids)
}

fn panel_of<'a>(clips: &Clips, ask: &'a dyn Fn(ClipAsk)) -> ClipboardPanel<'a> {
    let arrow = Arrow { side: Side::Top, at: 170.0 };
    let most = 900.0;
    ClipboardPanel::new(
        (Language::EnUs, 1.0, clock()),
        most,
        clips.clone(),
        |_| Some(((0, 0), arrow)),
        ask,
    )
}

fn typed(panel: &mut ClipboardPanel<'_>, text: &str) {
    for ch in text.chars() {
        assert!(panel.on_char(ch), "{ch:?} of {text:?}");
    }
}

fn middle(r: UiRect) -> (f32, f32) {
    (r.cx(), r.cy())
}

/// The middle of a copy's row, off its buttons.
fn row_at(panel: &ClipboardPanel<'_>, id: u64) -> (f32, f32) {
    let r = panel.on_card(panel.list.row(id).expect("it is listed"));
    (100.0, r.cy())
}

fn tools_of(panel: &mut ClipboardPanel<'_>, id: u64) -> [UiRect; 2] {
    let r = panel.on_card(panel.list.row(id).unwrap());
    let clip = panel.list.clip(id).unwrap().clone();
    let end = panel.text_end(&clip);
    panel.tools(r, end)
}

fn click(panel: &mut ClipboardPanel<'_>, (x, y): (f32, f32)) -> PanelAction {
    panel.on_click(x, y);
    panel.on_release(x, y)
}

fn closes(action: &PanelAction) -> bool {
    matches!(action, PanelAction::Close(PanelOutcome::Closed))
}

fn labels(action: PanelAction) -> Vec<(u32, bool)> {
    let PanelAction::ContextMenu { entries, .. } = action else {
        panic!("no menu");
    };
    let items = entries.into_iter().filter_map(|entry| match entry {
        GlassMenuEntry::Item { id, enabled, .. } => Some((id, enabled)),
        _ => None,
    });
    items.collect()
}

fn settle(panel: &mut ClipboardPanel<'_>) -> usize {
    for frame in 0..600 {
        if !panel.is_animating() {
            return frame;
        }
        panel.animate_dirty(FRAME);
    }
    panic!("it never comes to rest");
}

#[test]
fn enter_pastes_what_was_copied_last_and_shift_leaves_its_format_out() {
    let (clips, ids) = copied(&["one", "two", "three"]);
    let asked = RefCell::new(Vec::new());
    let ask = |what| asked.borrow_mut().push(what);
    let mut panel = panel_of(&clips, &ask);
    assert_eq!(panel.active, Some(ids[2]));
    assert!(closes(&panel.on_key(VK_RETURN.0)));
    assert!(asked.borrow().is_empty(), "only as the card goes");
    panel.on_close();
    assert_eq!(asked.take(), [ClipAsk::Paste { id: ids[2], plain: false }]);

    // Pinned ones are first in the list, and still not what Enter pastes.
    clips.pin(ids[0], true);
    let rich = ClipContents { html: Some(b"<b>bold</b>".to_vec()), ..text("bold") };
    let rich = clips.copy(rich, None, *NOON);
    let mut panel = panel_of(&clips, &ask);
    assert_eq!(panel.list.ids().next(), Some(ids[0]));
    assert_eq!(panel.active, Some(rich));
    let (x, y) = row_at(&panel, rich);
    let menu = labels(panel.on_right_click(x, y));
    assert_eq!(menu.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [1, 2, 3, 4, 7]);
    assert!(closes(&panel.on_context_menu(MENU_PLAIN)));
    panel.on_close();
    assert_eq!(asked.take(), [ClipAsk::Paste { id: rich, plain: true }]);
}

#[test]
fn the_keys_go_through_the_copies_and_stop_at_the_ends() {
    let (clips, ids) = copied(&["a", "b", "c", "d"]);
    let mut panel = panel_of(&clips, NOBODY);
    let go = |panel: &mut ClipboardPanel<'_>, key: u16| {
        panel.on_key(key);
        panel.active.and_then(|id| ids.iter().position(|&one| one == id)).unwrap()
    };
    assert_eq!(go(&mut panel, VK_UP.0), 3);
    assert_eq!(go(&mut panel, VK_DOWN.0), 2);
    assert_eq!(go(&mut panel, VK_END.0), 0);
    assert_eq!(go(&mut panel, VK_DOWN.0), 0);
    assert_eq!(go(&mut panel, VK_HOME.0), 3);
    // Tab goes to the button beside the field, and what is typed comes back from there.
    panel.on_key(VK_TAB.0);
    assert!(panel.on_more && !panel.on_char(' '));
    let menu = labels(panel.on_key(VK_RETURN.0));
    assert_eq!(menu, [(MENU_CLEAR, true), (MENU_SETTINGS, true)]);
    typed(&mut panel, "b");
    assert!(!panel.on_more);
    assert_eq!(panel.active, Some(ids[1]));
}

#[test]
fn a_search_lists_what_has_it_and_escape_clears_it_first() {
    let (clips, ids) = copied(&["São Paulo", "https://example.com/paulo", "nothing"]);
    let mut panel = panel_of(&clips, NOBODY);
    typed(&mut panel, "paulo");
    assert_eq!(panel.list.ids().collect::<Vec<_>>(), [ids[1], ids[0]]);
    assert_eq!(panel.active, Some(ids[1]));
    typed(&mut panel, " sao");
    assert_eq!(panel.list.ids().collect::<Vec<_>>(), [ids[0]]);
    typed(&mut panel, "x");
    assert!(panel.list.rows.is_empty() && panel.active.is_none());
    assert!(matches!(panel.on_key(VK_RETURN.0), PanelAction::None));
    assert!(matches!(panel.on_key(VK_ESCAPE.0), PanelAction::Redraw));
    assert_eq!((panel.query.is_empty(), panel.active), (true, Some(ids[2])));
    assert!(closes(&panel.on_key(VK_ESCAPE.0)));
}

#[test]
fn deleting_goes_on_to_the_next_and_pinning_stays_with_the_copy() {
    let (clips, ids) = copied(&["a", "b", "c", "d"]);
    let mut panel = panel_of(&clips, NOBODY);
    panel.on_key(VK_DOWN.0);
    panel.on_key(VK_DELETE.0);
    assert_eq!(panel.active, Some(ids[1]), "the one under it");
    assert_eq!(clips.list().len(), 3);
    panel.on_key(VK_END.0);
    panel.on_key(VK_DELETE.0);
    assert_eq!(panel.active, Some(ids[1]), "the last one now");
    // With the caret before something it is the field's.
    typed(&mut panel, "b");
    panel.on_key(VK_HOME.0);
    panel.on_key(VK_DELETE.0);
    assert_eq!((clips.list().len(), panel.query.is_empty()), (2, true));

    let (x, y) = row_at(&panel, ids[1]);
    panel.on_hover(Some((x, y)));
    let [pin, delete] = tools_of(&mut panel, ids[1]);
    let (px, py) = middle(pin);
    assert_eq!(panel.spot(px, py), Some(Spot::Pin(ids[1])));
    click(&mut panel, (px, py));
    assert!(panel.list.clip(ids[1]).unwrap().pinned);
    assert_eq!(panel.list.ids().next(), Some(ids[1]), "it went up");
    assert_ne!(middle(delete), middle(tools_of(&mut panel, ids[1])[1]));
    let (px, py) = middle(tools_of(&mut panel, ids[1])[1]);
    click(&mut panel, (px, py));
    assert_eq!(panel.list.ids().collect::<Vec<_>>(), [ids[3]]);
}

#[test]
fn the_menus_do_what_they_say() {
    let clips = Clips::made_up();
    let link = clips.copy(text("www.example.com/a"), app("Web"), *NOON - 5);
    let gone = ClipContents { files: vec!["Z:\\none\\gone.txt".into()], ..ClipContents::default() };
    let gone = clips.copy(gone, None, *NOON);
    let asked = RefCell::new(Vec::new());
    let ask = |what| asked.borrow_mut().push(what);
    let mut panel = panel_of(&clips, &ask);

    let (x, y) = row_at(&panel, link);
    assert!(labels(panel.on_right_click(x, y)).contains(&(MENU_LINK, true)));
    assert!(closes(&panel.on_context_menu(MENU_LINK)));
    panel.on_close();
    assert_eq!(asked.take(), [ClipAsk::OpenLink("https://www.example.com/a".into())]);

    // Files that are not there any more can only be pinned and deleted.
    let until = Instant::now() + Duration::from_secs(5);
    while !panel.is_gone(&clips.list()[0]) {
        assert!(Instant::now() < until, "nobody looked for the file");
        std::thread::sleep(Duration::from_millis(1));
    }
    let (x, y) = row_at(&panel, gone);
    let on: Vec<u32> = labels(panel.on_right_click(x, y))
        .into_iter()
        .filter_map(|(id, enabled)| enabled.then_some(id))
        .collect();
    assert_eq!(on, [MENU_PLAIN, MENU_PIN, MENU_DELETE]);
    assert!(!closes(&click(&mut panel, (x, y))));

    clips.pin(link, true);
    panel.on_wake();
    panel.on_context_menu(MENU_CLEAR);
    assert_eq!(panel.list.ids().collect::<Vec<_>>(), [link]);
    let menu = labels(click(&mut panel, middle(UiRect::new(303.5, 11.0, 26.5, 26.5))));
    assert_eq!(menu, [(MENU_CLEAR, false), (MENU_SETTINGS, true)]);
}

#[test]
fn only_addresses_are_opened() {
    let same = |link: &str| assert_eq!(address_of(link).as_deref(), Some(link));
    same("https://example.com");
    same("HTTP://example.com");
    same("mailto:someone@example.com");
    assert_eq!(address_of(" www.example.com "), Some("https://www.example.com".into()));
    for no in ["file:///C:/a.exe", "C:\\a.exe", "ms-settings:", "javascript:alert(1)", "\\\\pc\\a"] {
        assert_eq!(address_of(no), None, "{no}");
    }
}

#[test]
fn the_card_is_as_high_as_its_list_and_shows_the_chosen_one() {
    let none = Clips::made_up();
    let mut panel = panel_of(&none, NOBODY);
    assert_eq!(panel.height, HEIGHTS[0]);
    assert!(matches!(panel.on_key(VK_RETURN.0), PanelAction::None));
    assert!(matches!(panel.on_key(VK_DOWN.0), PanelAction::Redraw));

    let texts: Vec<String> = (0..60).map(|i| format!("copy {i}")).collect();
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    let (clips, _) = copied(&texts);
    let mut panel = panel_of(&clips, NOBODY);
    assert_eq!((panel.height, panel.scroll.value), (HEIGHTS[1], 0.0));
    let is_whole = |panel: &ClipboardPanel<'_>| {
        let r = panel.on_card(panel.list.row(panel.active.unwrap()).unwrap());
        r.y >= LIST_TOP && r.bottom() <= panel.height
    };
    for key in [VK_DOWN.0; 12].into_iter().chain([VK_NEXT.0, VK_NEXT.0, VK_PRIOR.0, VK_END.0]) {
        panel.on_key(key);
        assert!(is_whole(&panel), "after {key:#x}");
    }
    assert_eq!(panel.scroll.target, panel.scroll_end());
    panel.on_key(VK_HOME.0);
    assert_eq!(panel.scroll.target, 0.0, "with the title of its part");
}

#[test]
fn everything_comes_to_rest() {
    let texts: Vec<String> = (0..30).map(|i| format!("copy {i}")).collect();
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    let (clips, ids) = copied(&texts);
    let mut panel = panel_of(&clips, NOBODY);
    panel.moves.calm = false;
    panel.on_open(true, (0, 0));
    assert!(panel.is_animating());
    settle(&mut panel);
    assert!(panel.glass_shrink().is_none());
    // A copy that comes while it is open, one that goes, the pointer, the wheel past the end.
    clips.copy(text("new"), None, *NOON);
    assert!(panel.on_wake());
    assert!(settle(&mut panel) > 3);
    panel.on_hover(Some(row_at(&panel, ids[28])));
    assert!(settle(&mut panel) > 1);
    panel.on_key(VK_DELETE.0);
    let (ghosts, _) = panel.moves.ghosts();
    assert_eq!(ghosts.len(), 1);
    settle(&mut panel);
    assert!(panel.moves.ghosts().0.is_empty());
    panel.on_wheel(3.0);
    settle(&mut panel);
    assert_eq!(panel.scroll.value, 0.0);
    panel.on_wheel(-300.0);
    settle(&mut panel);
    assert_eq!((panel.scroll.value, panel.moves.bar.value), (panel.scroll_end(), 0.0));
    assert_eq!(panel.on_close(), Some(CLOSING));
    settle(&mut panel);
}

/// The copies the snapshots show, all made up.
fn sample() -> Clips {
    let clips = Clips::made_up();
    let real = |path: &str, name: &str| Some(ClipApp { path: path.into(), name: name.into() });
    let windows = std::env::var("SystemRoot").unwrap_or_default();
    let notepad = format!("{windows}\\System32\\notepad.exe");
    let explorer = format!("{windows}\\explorer.exe");
    let paint = format!("{windows}\\regedit.exe");
    clips.copy(text("Rua das Laranjeiras, 120"), real(&notepad, "Bloco de Notas"), *NOON - 9 * DAY);
    let pinned = clips.copy(text("contato@exemplo.com.br"), real(&notepad, "Bloco de Notas"), *NOON - 3 * DAY);
    clips.pin(pinned, true);
    clips.copy(text("fn main() {\n    println!(\"olá\");\n}"), real(&paint, "Editor"), *NOON - DAY);
    let files = vec![notepad.clone(), explorer.clone()];
    let files = ClipContents { files, ..ClipContents::default() };
    clips.copy(files, real(&explorer, "Finder"), *NOON - 7200);
    let gone = vec!["Z:\\nada\\relatorio-final.pdf".to_string()];
    let gone = ClipContents { files: gone, ..ClipContents::default() };
    clips.copy(gone, real(&explorer, "Finder"), *NOON - 3000);
    let photo = desktop_backdrop(640, 360);
    let rgb: Vec<u8> = photo.iter().flat_map(|px| [16, 8, 0].map(|part| (px >> part) as u8)).collect();
    let photo = crate::test_png::encode_png(640, 360, &rgb);
    let photo = ClipContents { png: Some(photo), ..ClipContents::default() };
    clips.copy(photo, real(&paint, "Editor"), *NOON - 900);
    clips.copy(text("https://www.exemplo.com/noticias/2026/12"), app("Navegador"), *NOON - 300);
    let long = "A reunião de quinta passou para as 15h, na sala do segundo andar. Leve o relatório \
                impresso e avise quem não estiver no grupo.";
    clips.copy(text(long), real(&notepad, "Bloco de Notas"), *NOON - 20);
    clips
}

/// The panel over a desktop, through the real glass shader (headless, no window), as `clips-*.png`:
/// `MAKO_PANEL_SNAPSHOT_DIR=<dir> cargo test -p platform-windows clipboard_panel_snapshot -- --ignored`
#[test]
#[ignore = "writes PNG snapshots for manual review"]
fn clipboard_panel_snapshot() {
    use crate::glass_menu::gpu::tests::HeadlessMenuGpu;
    let Some(dir) = std::env::var_os("MAKO_PANEL_SNAPSHOT_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    // SAFETY: For the pictures; the test's thread ends with it.
    let _ = unsafe {
        windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        )
    };
    let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
    type Set = fn(&mut ClipboardPanel<'_>);
    let states: [(&str, Language, bool, Set); 7] = [
        ("opened", Language::PtBr, true, |_| {}),
        ("hover", Language::PtBr, true, |panel| {
            panel.on_key(VK_HOME.0);
            let id = panel.list.ids().nth(1).unwrap();
            let r = tools_of(panel, id)[0];
            panel.on_hover(Some(middle(r)));
        }),
        ("scrolled", Language::PtBr, true, |panel| {
            panel.on_wheel(-2.5);
        }),
        ("search", Language::PtBr, true, |panel| typed(panel, "bloco")),
        ("nothing", Language::PtBr, true, |panel| typed(panel, "zzqx")),
        ("empty", Language::PtBr, false, |_| {}),
        ("keys", Language::DeDe, true, |panel| _ = panel.on_key(VK_TAB.0)),
    ];
    let clips = sample();
    for (theme_name, theme) in [("light", DockTheme::light()), ("dark", DockTheme::dark())] {
        for scale in [1.0f32, 1.5, 2.0] {
            for (name, lang, full, set) in &states {
                if scale == 1.5 && *name != "hover" {
                    continue;
                }
                let arrow = Arrow { side: Side::Top, at: 170.0 * scale };
                let clips = if *full { clips.clone() } else { Clips::made_up() };
                let mut panel = ClipboardPanel::new(
                    (*lang, scale, clock()),
                    900.0,
                    clips.clone(),
                    |_| Some(((0, 0), arrow)),
                    NOBODY,
                );
                // Everything it shows is asked for, and waited for.
                let until = Instant::now() + Duration::from_secs(20);
                for clip in clips.list() {
                    let mut wants = vec![picture_of_clip(&clip)];
                    if clip.kind == ClipKind::Image {
                        wants.push(Want::Image(clip.id));
                    }
                    while !wants.iter().all(|want| panel.pictures.get(want).is_some()) {
                        assert!(Instant::now() < until, "a picture never came");
                        std::thread::sleep(Duration::from_millis(2));
                    }
                }
                set(&mut panel);
                panel.aim();
                let margin = (40.0 * scale).round();
                let side = |dip: f32| ((dip * scale).round() + margin * 2.0) as u32;
                let (w, h) = (side(WIDTH), side(panel.height));
                let backdrop = desktop_backdrop(w, h);
                let rgb = render_panel_glass(
                    &gpu, &mut panel, scale, &theme, (w, h), margin, &backdrop, 0.0, 1.0,
                );
                let file = dir.join(format!("clips-{name}-{theme_name}-{scale}.png"));
                std::fs::write(file, crate::test_png::encode_png(w, h, &rgb)).unwrap();
            }
        }
    }
}

/// Opened by a text cursor, pointed at, scrolled, searched, and the first of what was found pasted.
/// It takes no focus. Film it with `ffmpeg -f lavfi -i ddagrab=output_idx=1`.
#[test]
#[ignore = "shows a window on the second display"]
fn clipboard_panel_live() {
    use crate::dcomp::DCompContext;
    use crate::dock_capture::CaptureSource;
    use crate::glass_panels::emoji::tests::Hand;

    let displays = crate::dpi::all_monitors_metrics();
    let Some(second) = displays.iter().map(|m| m.metrics).find(|m| m.screen_rect.x < 0) else {
        eprintln!("no display left of the main one");
        return;
    };
    let _com = crate::tracker::ComStaGuard::init();
    let screen = second.screen_rect;
    let ctx = DCompContext::new().unwrap();
    let capture = CaptureSource::start(&ctx).unwrap();
    std::thread::sleep(Duration::from_millis(600));
    let clips = sample();
    let copied = clips.clone();
    let played = std::thread::spawn(move || {
        let hand = Hand::on_the_panel();
        hand.wait(1200);
        for y in [90.0, 170.0, 230.0, 290.0] {
            hand.point(150.0, y);
            hand.wait(250);
        }
        for _ in 0..3 {
            hand.wheel(-1);
            hand.wait(150);
        }
        hand.wait(600);
        // Something is copied while it is open.
        copied.copy(text("copiado agora"), app("Notes"), unix_now());
        hand.wait(900);
        hand.type_in("reuni");
        hand.wait(900);
        hand.key(VK_RETURN.0);
        // Again, now that the glass is warm.
        hand.wait(1200);
        let hand = Hand::on_the_panel();
        hand.wait(1200);
        hand.key(VK_ESCAPE.0);
    });
    MOVES.set(true);
    let asked = RefCell::new(Vec::new());
    let ask = |what| asked.borrow_mut().push(what);
    let backdrop = || GlassBackdropContext {
        dcomp_ctx: Some(&ctx),
        capture_source: Some(&capture),
        dock_material: true,
        ..Default::default()
    };
    let caret = Some(ScreenRect::new(screen.x + 600, screen.y + 120, 2, 20));
    let mut aim = ClipAim::default();
    aim.caret = caret;
    let says = (Language::PtBr, true);
    let theme = DockTheme::dark();
    assert!(show_clipboard_panel(aim, (screen, 1.0), &theme, says, &clips, &ask, backdrop()));
    std::thread::sleep(Duration::from_millis(600));
    assert!(!show_clipboard_panel(aim, (screen, 1.0), &theme, says, &clips, &ask, backdrop()));
    played.join().unwrap();
    let [ClipAsk::Paste { id, plain: false }] = asked.take()[..] else {
        panic!("it was not pasted");
    };
    assert!(clips.contents(id).unwrap().text.unwrap().starts_with("A reuni"));
}

#[test]
fn a_picture_that_comes_leaves_the_list_as_it_is() {
    let (clips, _) = copied(&["one", "two", "three"]);
    let mut panel = panel_of(&clips, NOBODY);
    // Were they listed anew, it would be as it was.
    panel.list.clips[0].text = "another".into();
    assert!(panel.on_wake(), "the picture is not shown");
    assert_eq!(panel.list.clips[0].text, "another");
    clips.copy(text("four"), app("Notes"), *NOON);
    assert!(panel.on_wake());
    assert_eq!(panel.list.clips.len(), 4);
}
