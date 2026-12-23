//! The launcher's behaviour, with no window, no real Dock and no button of this PC pressed
//! (`Side::go_live` is never called).

use shell_core::calendar::{Date, Event};
use shell_core::{LauncherSize, MediaPlaybackState};

use super::super::{MenuPalette, PanelFonts, xrgb_to_rgb};
use super::plan::{FOOT_INSET, INSET};
use super::side::{Level, Quick};
use super::*;
use crate::glass_menu::gpu::tests::HeadlessMenuGpu;
use super::super::page_turn::{PagePicture, picture_of};
use crate::launcher::pour::CORNER;
use crate::launcher::snapshots::{behind_in, desktop, scene, snapshot_dir, write_png};

#[path = "style_tests.rs"]
mod styles;

/// A display no real Dock is on, as what the Docks say is the whole process's.
const DISPLAY: ScreenRect = ScreenRect::new(-6000, 0, 1920, 1080);

fn dock_on(display: ScreenRect, side: DockSide, scale: f32) -> DockGlass {
    let (long, thick, edge) = (760.0 * scale, 62.0 * scale, 8.0 * scale);
    let (x, y) = (display.x as f32, display.y as f32);
    let (w, h) = (display.width as f32, display.height as f32);
    let now = match side {
        DockSide::Bottom => [x + (w - long) * 0.5, y + h - edge - thick, long, thick],
        DockSide::Left => [x + edge, y + (h - long) * 0.5, thick, long],
        DockSide::Right => [x + w - edge - thick, y + (h - long) * 0.5, thick, long],
    };
    DockGlass {
        now,
        rest: now,
        corner_radius: 18.6 * scale,
        side,
    }
}

fn catalog() -> Arc<[SpotlightItem]> {
    let item = |kind, title: &str, target: String| SpotlightItem {
        kind,
        title: title.into(),
        subtitle: target.clone(),
        target,
    };
    let apps = [
        "Steam", "Visual Studio Code", "Spotify", "Discord", "Firefox", "Blender", "Figma",
        "Terminal", "Notion", "OBS Studio", "Calculadora", "Ávila Player", "Word", "Excel",
        "PowerPoint", "Photoshop", "Illustrator", "Audacity", "GIMP", "Krita", "VLC", "7-Zip",
        "Paint", "Bloco de Notas", "Câmera", "Relógio", "Mapas", "Fotos", "Xbox", "Zoom",
        "Slack", "Telegram", "WhatsApp", "Signal", "Postman", "Docker Desktop", "GitKraken",
        "Unity Hub",
    ];
    let files = [
        "Contrato revisado.docx", "foto-viagem.png", "Orçamento 2026.xlsx",
        "Apresentação do projeto.pptx", "notas.txt",
        "A very long file name that cannot fit its row.pdf", "render-final.mp4", "main.rs",
        "leitura.epub", "Projetos",
    ];
    let clips = [
        "https://mako.example/launcher",
        "Reunião na quinta às 15h, levar o contrato revisado e o orçamento do segundo semestre.",
        "fn main() {\n    println!(\"olá\");\n}",
        "#0A84FF",
        "Um texto copiado que é bem mais comprido do que o cartão mostra, para ver onde ele é \
         cortado quando passa das linhas que cabem ali dentro sem encostar na borda de baixo.",
    ];
    let apps = apps
        .iter()
        .map(|name| item(SpotlightItemKind::App, name, format!("C:\\Apps\\{name}.lnk")));
    let files = files
        .iter()
        .map(|name| item(SpotlightItemKind::RecentFile, name, format!("C:\\Docs\\{name}")));
    let clips = clips
        .iter()
        .map(|text| item(SpotlightItemKind::Clipboard, text, (*text).to_owned()));
    apps.chain(files).chain(clips).collect()
}

/// Every card, and every tab.
fn all_cards() -> LauncherPreferences {
    let mut all = LauncherPreferences {
        tabs: LauncherTab::ALL.map(Some),
        ..LauncherPreferences::default()
    };
    for (at, card) in LauncherCard::ALL.into_iter().enumerate() {
        all.put_card(at, Some(card));
    }
    all
}

fn opening(display: ScreenRect, scale: f32, lang: Language) -> LauncherOpening {
    LauncherOpening {
        monitor_rect: display,
        hmon_raw: 0,
        dpi_scale: scale,
        lang,
        use_24h: true,
        quick_actions: true,
        preferences: LauncherPreferences::default(),
        keeps_clips: true,
        catalog: catalog(),
        updates: CatalogUpdates::default(),
        control_center: ControlCenterState {
            wifi_supported: true,
            wifi_enabled: true,
            bluetooth_available: true,
            volume: 62,
            brightness: Some(80),
            ..ControlCenterState::default()
        },
        animated: true,
    }
}

fn panel_for(opening: &LauncherOpening, side: DockSide) -> LauncherPanel {
    let dock = dock_on(opening.monitor_rect, side, opening.dpi_scale);
    let now = spotlight_now_snapshot();
    let empty = (CalendarData::default(), Runtime::default());
    let light = DockTheme::light();
    let mut panel = LauncherPanel::new(opening, &light, dock, Usage::default(), empty, now);
    panel.open = Spring1D::new(1.0);
    panel
}

fn panel() -> LauncherPanel {
    panel_for(&opening(DISPLAY, 1.0, Language::PtBr), DockSide::Bottom)
}

fn panel_with(preferences: LauncherPreferences) -> LauncherPanel {
    let mut opening = opening(DISPLAY, 1.0, Language::PtBr);
    opening.preferences = preferences;
    panel_for(&opening, DockSide::Bottom)
}

fn settle(panel: &mut LauncherPanel) -> usize {
    let mut frames = 0;
    while panel.is_animating() {
        panel.animate_dirty(1.0 / 120.0);
        frames += 1;
        assert!(frames < 600, "the launcher never comes to rest");
    }
    frames
}

fn type_in(panel: &mut LauncherPanel, text: &str) {
    for ch in text.chars() {
        panel.on_char(ch);
    }
}

fn click(panel: &mut LauncherPanel, control: Control) -> PanelAction {
    let r = panel
        .rect_of(control)
        .unwrap_or_else(|| panic!("{control:?} is not there"));
    panel.on_click(r.cx(), r.cy());
    panel.on_drag_end();
    panel.on_release(r.cx(), r.cy())
}

/// Every display, scale and side of the Dock the launcher may open on.
fn places() -> Vec<(ScreenRect, f32, DockSide)> {
    let mut all = Vec::new();
    for (w, h) in [(1920, 1080), (1366, 768), (2560, 1440), (3840, 2160), (1280, 720), (1080, 1920)]
    {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            // Windows offers no scale that leaves less room than this.
            if (w as f32) / scale < 700.0 || (h as f32) / scale < 560.0 {
                continue;
            }
            let display = ScreenRect::new(-5000, 40, w, h);
            for side in [DockSide::Bottom, DockSide::Left, DockSide::Right] {
                all.push((display, scale, side));
            }
        }
    }
    all
}

/// What Settings can ask for, from everything to next to nothing, in every style.
fn choices() -> Vec<LauncherPreferences> {
    let mut all = Vec::new();
    for style in LauncherStyle::ALL {
        // By itself it has one size only.
        let sizes = if style.floats() { 1 } else { LauncherSize::ALL.len() };
        let own = choices_as_classic(&LauncherSize::ALL[..sizes]).into_iter();
        all.extend(own.map(|preferences| LauncherPreferences { style, ..preferences }));
    }
    all
}

fn choices_as_classic(sizes: &[LauncherSize]) -> Vec<LauncherPreferences> {
    let mut all = Vec::new();
    for &size in sizes {
        all.push(LauncherPreferences {
            size,
            ..LauncherPreferences::default()
        });
        all.push(LauncherPreferences {
            size,
            ..all_cards()
        });
        all.push(LauncherPreferences {
            size,
            show_column: false,
            show_recent_files: false,
            ..LauncherPreferences::default()
        });
        all.push(LauncherPreferences {
            size,
            show_most_used: false,
            show_power: false,
            ..LauncherPreferences::default()
        });
        let mut bare = LauncherPreferences {
            size,
            show_column: false,
            show_power: false,
            ..LauncherPreferences::default()
        };
        for at in (1..LauncherTab::ALL.len()).rev() {
            bare.put_tab(at, None);
        }
        all.push(bare);
    }
    all
}

#[test]
fn it_fits_every_display_beside_its_dock_however_it_is_set_up() {
    for (display, scale, side) in places() {
        for preferences in choices() {
            let dock = dock_on(display, side, scale);
            let (card, plan) = place(display, dock, scale, &Choice::of(&preferences));
            let at = format!("{display:?} at {scale} {side:?} {:?}: {card:?}", preferences.size);
            assert!(card.x >= display.x && card.right() <= display.right(), "{at}");
            assert!(card.y >= display.y && card.bottom() <= display.bottom(), "{at}");
            assert!(plan.apps.rows >= 1 && plan.field.w >= 200.0, "{at} {plan:?}");
            assert!(plan.used.is_none_or(|grid| grid.rows >= 1), "{at}");
            let [dx, dy, dw, _] = dock.rest;
            let gap = match side {
                DockSide::Bottom => dy - card.bottom() as f32,
                DockSide::Left => card.x as f32 - (dx + dw),
                DockSide::Right => dx - card.right() as f32,
            };
            if preferences.style.floats() {
                assert!(gap >= GAP * scale - 1.0, "clear of the Dock: {at}");
            } else {
                assert!((gap - GAP * scale).abs() <= 1.0, "{at}");
            }
        }
    }
}

/// Nothing that can be pressed is outside the panel or over anything else, on any page.
#[test]
fn what_can_be_pressed_is_inside_the_panel_and_never_overlaps() {
    for (display, scale, side) in places() {
        for preferences in choices() {
            let mut opening = opening(display, scale, Language::PtBr);
            opening.preferences = preferences;
            let mut panel = panel_for(&opening, side);
            panel.side.play(side::playing(None));
            let mut pages: Vec<Page> = panel.choice.tabs.iter().copied().map(Page::Tab).collect();
            if panel.plan.style.floats() {
                pages.push(Page::Tab(LauncherTab::Home));
            } else {
                pages.extend([Page::Account, Page::Confirm(PowerAction::Restart)]);
            }
            for (page, split) in pages.into_iter().flat_map(|page| [(page, false), (page, true)]) {
                panel.turn_to(page, 0.0);
                panel.grown = panel.wants().map(Spring1D::new);
                panel.set_split(split && panel.plan.power.is_some());
                let view = panel.view_rect();
                let (w, h) = (panel.card.width as f32, panel.card.height as f32);
                let mut controls = panel.controls();
                // What is scrolled out of the view is not there to press.
                controls.retain(|&(control, r)| {
                    !panel.scrolls(control) || r.bottom() <= view.bottom() + 0.5
                });
                // What the bar of one by itself has is in the field, beside its text.
                let alone = panel.plan.style.floats();
                let field = if alone { panel.text_rect() } else { panel.px(panel.plan.field) };
                let at = format!("{page:?} {split} on {display:?} at {scale} {side:?} {preferences:?}");
                for (i, (control, r)) in controls.iter().enumerate() {
                    assert!(r.x >= 0.0 && r.y >= 0.0, "{control:?} {at}");
                    assert!(r.right() <= w && r.bottom() <= h, "{control:?} {r:?} {at}");
                    let others = controls[i + 1..].iter().map(|&(_, q)| q);
                    for q in others.chain([field]) {
                        let apart = r.right() <= q.x + 0.5
                            || q.right() <= r.x + 0.5
                            || r.bottom() <= q.y + 0.5
                            || q.bottom() <= r.y + 0.5;
                        assert!(apart, "{control:?} {r:?} over {q:?} {at}");
                    }
                }
            }
        }
    }
}

#[test]
fn every_raised_card_has_its_glass() {
    for preferences in choices() {
        let mut panel = panel_with(preferences);
        for tab in panel.choice.tabs.clone() {
            panel.turn_to(Page::Tab(tab), 0.0);
            let raised = panel.raised().len();
            assert!(raised <= crate::glass_menu::gpu::MAX_GLASS_CARDS, "{tab:?}: {raised}");
            settle(&mut panel);
            assert_eq!(panel.face().count, raised);
        }
    }
}

#[test]
fn only_what_was_chosen_is_there() {
    let mut chosen = LauncherPreferences {
        show_power: false,
        show_recent_files: false,
        ..LauncherPreferences::default()
    };
    chosen.put_tab(0, Some(LauncherTab::Actions));
    let tabs = chosen.shown_tabs();
    let panel = panel_with(chosen);
    assert_eq!(panel.page, Page::Tab(LauncherTab::Actions), "it opens on the first tab");
    let shown: Vec<LauncherTab> = panel.plan.tabs.iter().map(|(tab, _)| *tab).collect();
    assert_eq!(shown, tabs);
    let has = |panel: &LauncherPanel, wanted: fn(&Control) -> bool| {
        panel.controls().iter().any(|(control, _)| wanted(control))
    };
    assert!(!has(&panel, |c| matches!(c, Control::Power)));
    assert!(has(&panel, |c| matches!(c, Control::Part(_))));

    let mut home = LauncherPreferences {
        show_column: false,
        ..LauncherPreferences::default()
    };
    for at in (1..LauncherTab::ALL.len()).rev() {
        home.put_tab(at, None);
    }
    let panel = panel_with(home);
    assert!(!has(&panel, |c| matches!(c, Control::Part(_))), "no side column");
    assert!(panel.plan.tab_bar.is_none(), "one tab needs no bar");
    assert!(!has(&panel, |c| matches!(c, Control::More(_))), "nor links to the others");
    assert!(has(&panel, |c| matches!(c, Control::App(_))));
    assert!(has(&panel, |c| matches!(c, Control::File(_))));
}

#[test]
fn the_arrows_reach_everything_and_escape_goes_back_a_step_at_a_time() {
    let mut panel = panel();
    panel.on_key(VK_DOWN.0);
    assert_eq!(panel.active, Some(Control::App(0)));
    panel.on_key(VK_RIGHT.0);
    assert_eq!(panel.active, Some(Control::App(1)));
    panel.on_key(VK_LEFT.0);
    panel.on_key(VK_LEFT.0);
    assert!(matches!(panel.active, Some(Control::Part(_))), "into the side column");
    panel.on_key(VK_RIGHT.0);
    for _ in 0..8 {
        panel.on_key(VK_DOWN.0);
    }
    assert!(matches!(panel.active, Some(Control::Tab(_) | Control::Power)));
    // Tab goes through the whole page and comes round.
    let was = panel.active;
    let count = panel.controls().len();
    for _ in 0..count {
        panel.on_key(VK_TAB.0);
    }
    assert_eq!(panel.active, was);

    panel.point_at(Some(Control::Power));
    panel.on_key(VK_RETURN.0);
    assert!(panel.split.is_open());
    assert_eq!(panel.page, Page::Tab(LauncherTab::Home), "the page stays");
    settle(&mut panel);
    click(&mut panel, Control::Choose(PowerAction::ShutDown));
    assert_eq!(panel.page, Page::Confirm(PowerAction::ShutDown));
    panel.on_key(VK_ESCAPE.0);
    assert_eq!(panel.page, Page::Tab(LauncherTab::Home));
    panel.on_navigate_history(1);
    assert_eq!(panel.page, Page::Confirm(PowerAction::ShutDown));
    panel.on_navigate_history(-1);
    assert_eq!(panel.page, Page::Tab(LauncherTab::Home));
    type_in(&mut panel, "st");
    assert!(panel.searching());
    panel.on_key(VK_ESCAPE.0);
    assert!(!panel.searching());
    // On a tab, Esc closes, wherever one came from.
    click(&mut panel, Control::Tab(LauncherTab::Files));
    assert!(matches!(
        panel.on_key(VK_ESCAPE.0),
        PanelAction::Close(PanelOutcome::Closed)
    ));
}

#[test]
fn the_tabs_turn_and_the_drop_goes_with_them() {
    let mut panel = panel_with(all_cards());
    settle(&mut panel);
    let at = |panel: &LauncherPanel| panel.face().drop;
    let home = panel.rect_of(Control::Tab(LauncherTab::Home)).unwrap();
    assert!((at(&panel).lead[0] - home.cx()).abs() < 0.5);
    for tab in [LauncherTab::Actions, LauncherTab::Clipboard, LauncherTab::Files] {
        assert!(matches!(click(&mut panel, Control::Tab(tab)), PanelAction::Redraw));
        assert_eq!(panel.page, Page::Tab(tab));
        let turning = panel.face();
        let width = panel.page_rect().w;
        assert!(turning.slid.abs() > width, "the page comes in from beyond the edge");
        assert_eq!(turning.going, [0.0, 1.0], "and the one before it is still in its place");
        settle(&mut panel);
        let there = panel.rect_of(Control::Tab(tab)).unwrap();
        let drop = at(&panel);
        assert!((drop.lead[0] - there.cx()).abs() < 0.5);
        assert!((drop.tail[0] - there.cx()).abs() < 0.5);
        assert!((drop.waist - drop.lead[3]).abs() < 0.5, "whole again at rest");
        assert!(panel.face().shown > 0.999 && panel.face().slid.abs() < 0.1);
        assert_eq!(panel.face().going[1], 0.0, "nothing is left of the one before");
    }
    // The drop gives way to the results, and comes back.
    type_in(&mut panel, "st");
    settle(&mut panel);
    assert!(at(&panel).alpha < 0.01);
    panel.on_key(VK_ESCAPE.0);
    settle(&mut panel);
    assert!(at(&panel).alpha > 0.99);
    assert_eq!(panel.page, Page::Tab(LauncherTab::Files));
    // The header's links are the same tabs.
    panel.go(Page::Tab(LauncherTab::Home));
    click(&mut panel, Control::More(LauncherTab::Apps));
    assert_eq!(panel.page, Page::Tab(LauncherTab::Apps));
    // The one beside, round and round.
    for _ in 0..LauncherTab::ALL.len() {
        panel.step_tab(false);
    }
    assert_eq!(panel.page, Page::Tab(LauncherTab::Apps));
    panel.step_tab(true);
    assert_eq!(panel.page, Page::Tab(LauncherTab::Home));
}

#[test]
fn shutting_down_and_restarting_ask_first_and_the_safe_answer_is_chosen() {
    for action in [PowerAction::ShutDown, PowerAction::Restart] {
        let mut panel = panel();
        let choose = |panel: &mut LauncherPanel, action| {
            click(panel, Control::Power);
            settle(panel);
            assert!(matches!(click(panel, Control::Choose(action)), PanelAction::Redraw));
            assert!(!panel.split.is_open(), "its drops run back as it asks");
            assert_eq!((panel.page, panel.active), (Page::Confirm(action), Some(Control::Cancel)));
        };
        choose(&mut panel, action);
        panel.on_key(VK_RETURN.0);
        assert_eq!(panel.page, Page::Tab(LauncherTab::Home));
        // Another one chosen while it asks takes its place, and cancelling leaves both.
        choose(&mut panel, PowerAction::ShutDown);
        choose(&mut panel, action);
        click(&mut panel, Control::Cancel);
        assert_eq!(panel.page, Page::Tab(LauncherTab::Home));
        choose(&mut panel, action);
        assert!(matches!(
            click(&mut panel, Control::Confirm),
            PanelAction::Close(PanelOutcome::Power(chosen)) if chosen == action
        ));
    }
    let mut panel = panel();
    // The account's own: signing out asks, locking goes at once.
    click(&mut panel, Control::Account);
    click(&mut panel, Control::Choose(PowerAction::SignOut));
    assert_eq!(panel.page, Page::Confirm(PowerAction::SignOut));
    assert_eq!(panel.active, Some(Control::Cancel));
    click(&mut panel, Control::Cancel);
    assert_eq!(panel.page, Page::Account);
    assert!(matches!(
        click(&mut panel, Control::Choose(PowerAction::Lock)),
        PanelAction::Close(PanelOutcome::Power(PowerAction::Lock))
    ));
    // Sleep goes at once.
    let mut panel = self::panel();
    click(&mut panel, Control::Power);
    settle(&mut panel);
    assert!(matches!(
        click(&mut panel, Control::Choose(PowerAction::Sleep)),
        PanelAction::Close(PanelOutcome::Power(PowerAction::Sleep))
    ));
}

#[test]
fn the_power_button_splits_into_its_options_and_is_whole_again() {
    let mut panel = panel();
    settle(&mut panel);
    let whole = panel.face();
    assert_eq!((whole.split.count, whole.split.others), (1, 1.0));
    assert!(panel.rect_of(Control::Account).is_some());
    assert!(matches!(click(&mut panel, Control::Power), PanelAction::None));
    assert!(panel.is_animating() && panel.split.is_open());
    // No drop can be pressed before it is out, whatever is under it.
    let sleep = panel.rect_of(Control::Choose(PowerAction::Sleep)).unwrap();
    assert_eq!(panel.hit(sleep.cx(), sleep.cy()), None);
    // Only the bar is drawn again on the way, not the page.
    let room = panel.split_room().unwrap();
    while panel.is_animating() {
        if let ContentDirty::Rect(r) = panel.animate_dirty(1.0 / 120.0) {
            assert!(r.y >= panel.page_rect().bottom() && r.h <= room.h + 1.0, "{r:?}");
        }
    }
    let open = panel.face().split;
    assert_eq!((open.count, open.blend, open.others), (1 + split::DROPS, 0.0, 0.0));
    assert!(panel.rect_of(Control::Account).is_none(), "the drops have its place");
    assert_eq!(panel.hit(sleep.cx(), sleep.cy()), Some(Control::Choose(PowerAction::Sleep)));
    // Pointed at, one rises, and nothing is drawn again for it.
    panel.on_hover(Some((sleep.cx(), sleep.cy())));
    while panel.is_animating() {
        assert!(!panel.animate_dirty(1.0 / 120.0).is_dirty());
    }
    assert!(panel.face().split.pieces[1].lift > 0.2);
    // Its button again, a press elsewhere, another page and a search all have it whole.
    let ways: [fn(&mut LauncherPanel); 5] = [
        |panel| drop(click(panel, Control::Power)),
        |panel| drop(panel.on_click(panel.page_rect().right() - 1.0, panel.page_rect().bottom() + 2.0)),
        |panel| drop(click(panel, Control::Tab(LauncherTab::Files))),
        |panel| type_in(panel, "s"),
        |panel| drop(panel.on_key(VK_ESCAPE.0)),
    ];
    for (nth, way) in ways.into_iter().enumerate() {
        panel.set_split(true);
        for _ in 0..20 {
            panel.animate_dirty(1.0 / 120.0);
        }
        way(&mut panel);
        panel.on_drag_end();
        assert!(!panel.split.is_open(), "way {nth}");
        settle(&mut panel);
        assert_eq!(panel.face().split.count, 1, "way {nth}");
        assert!(panel.rect_of(Control::Account).is_some());
        panel.query.set_text("");
        panel.search();
    }
}

#[test]
fn the_keyboard_stays_among_the_drops_until_escape() {
    let mut panel = panel();
    panel.point_at(Some(Control::Power));
    panel.by_keys = true;
    panel.on_key(VK_RETURN.0);
    settle(&mut panel);
    assert_eq!(panel.active, Some(Control::Power), "the button it was, now the cross");
    let of = |action| Some(Control::Choose(action));
    panel.on_key(VK_LEFT.0);
    assert_eq!(panel.active, of(PowerAction::ShutDown));
    panel.on_key(VK_LEFT.0);
    panel.on_key(VK_LEFT.0);
    assert_eq!(panel.active, of(PowerAction::Sleep));
    panel.on_key(VK_LEFT.0);
    assert_eq!(panel.active, Some(Control::Power), "round and round");
    panel.on_key(VK_TAB.0);
    assert_eq!(panel.active, of(PowerAction::Sleep));
    panel.on_key(VK_END.0);
    assert_eq!(panel.active, Some(Control::Power));
    panel.on_key(VK_HOME.0);
    panel.on_key(VK_RIGHT.0);
    assert_eq!(panel.active, of(PowerAction::Restart));
    // Escape has them run back first, and only then leaves.
    assert!(matches!(panel.on_key(VK_ESCAPE.0), PanelAction::None));
    assert!(!panel.split.is_open());
    assert_eq!(panel.active, Some(Control::Power));
    assert!(matches!(panel.on_key(VK_ESCAPE.0), PanelAction::Close(PanelOutcome::Closed)));
    // Enter asks, with the safe answer chosen.
    panel.on_key(VK_RETURN.0);
    panel.on_key(VK_HOME.0);
    panel.on_key(VK_RIGHT.0);
    panel.on_key(VK_RETURN.0);
    assert_eq!(panel.page, Page::Confirm(PowerAction::Restart));
    assert_eq!(panel.active, Some(Control::Cancel));
    // A space presses, while something is typed too.
    type_in(&mut panel, "st");
    panel.set_split(true);
    assert!(!panel.on_char(' '));
    assert_eq!(panel.query.text(), "st");
}

#[test]
fn without_animations_the_bar_changes_at_once() {
    let mut opening = opening(DISPLAY, 1.0, Language::PtBr);
    opening.animated = false;
    let mut panel = panel_for(&opening, DockSide::Bottom);
    settle(&mut panel);
    click(&mut panel, Control::Power);
    assert!(!panel.split.is_moving() && panel.face().split.others == 0.0);
    assert!(panel.animate_dirty(1.0 / 120.0).is_dirty(), "and is drawn so");
    click(&mut panel, Control::Tab(LauncherTab::Files));
    let files = panel.rect_of(Control::Tab(LauncherTab::Files)).unwrap();
    assert!((panel.face().drop.tail[0] - files.cx()).abs() < 0.5);
}

/// Every name along the bottom is whole in its place, in every language, however narrow it gets.
#[test]
fn the_names_along_the_bottom_fit() {
    // Only the classic one has them, and each is as wide wherever it is.
    let mut widths = std::collections::HashMap::new();
    let mut classic = choices();
    classic.retain(|preferences| preferences.style == LauncherStyle::Classic);
    for lang in Language::ALL {
        for (display, scale, side) in places() {
            for &preferences in &classic {
                let mut opening = opening(display, scale, lang);
                opening.preferences = preferences;
                let panel = panel_for(&opening, side);
                let at = format!("{lang:?} on {display:?} at {scale} {side:?} {preferences:?}");
                for (name, room) in panel.foot_names() {
                    let w = *widths
                        .entry((name.to_string(), scale.to_bits()))
                        .or_insert_with(|| paint::foot_width(name, scale));
                    assert!(w <= room, "{name} is {w} of {room}: {at}");
                }
            }
        }
    }
    assert!(!widths.is_empty(), "none was measured");
}

#[test]
fn typing_searches_at_once_and_enter_opens_the_first_result() {
    let mut panel = panel();
    assert!(!panel.on_char(' '), "a space finds nothing");
    type_in(&mut panel, "spotif");
    assert_eq!(panel.active, Some(Control::Result(0)));
    match panel.on_key(VK_RETURN.0) {
        PanelAction::Close(PanelOutcome::LaunchApp(target)) => {
            assert_eq!(target, "C:\\Apps\\Spotify.lnk");
        }
        _ => panic!("Enter opens the app found"),
    }
    // Every result fits above the search field, and the column stays beside them.
    panel.query.set_text("a");
    panel.search();
    let last = panel.result_rect(panel.results.len() - 1);
    assert!(last.bottom() <= panel.page_rect().bottom() + 0.5);
    let column = panel.rect_of(Control::Part(Part::Clock)).unwrap();
    assert!(last.x >= column.right());
}

#[test]
fn keys_meant_for_a_game_open_nothing_under_a_still_pointer() {
    let mut panel = panel();
    let r = panel.rect_of(Control::App(0)).unwrap();
    panel.on_hover(Some((r.cx(), r.cy())));
    for vk in [VK_RETURN.0, VK_SPACE.0] {
        assert!(matches!(panel.on_key(vk), PanelAction::None));
    }
    panel.on_key(VK_RIGHT.0);
    assert!(matches!(
        panel.on_key(VK_SPACE.0),
        PanelAction::Close(PanelOutcome::LaunchApp(_))
    ));
}

#[test]
fn a_press_let_go_elsewhere_opens_nothing() {
    let mut panel = panel();
    let r = panel.rect_of(Control::App(0)).unwrap();
    let other = panel.rect_of(Control::App(3)).unwrap();
    panel.on_click(r.cx(), r.cy());
    let action = panel.on_release(other.cx(), other.cy());
    assert!(matches!(action, PanelAction::None));
    assert!(matches!(
        click(&mut panel, Control::App(0)),
        PanelAction::Close(PanelOutcome::LaunchApp(_))
    ));
}

#[test]
fn every_app_is_listed_by_name_and_scrolls_to_the_last() {
    let mut panel = panel();
    let apps = Page::Tab(LauncherTab::Apps);
    click(&mut panel, Control::Tab(LauncherTab::Apps));
    let names: Vec<String> = panel
        .apps
        .iter()
        .map(|&i| fold_latin_lower(&panel.catalog[i].title))
        .collect();
    assert!(names.is_sorted(), "{names:?}");
    assert!(panel.scroll_end() > 0.0);
    panel.on_wheel(-100.0);
    settle(&mut panel);
    assert_eq!(panel.scroll.value, panel.scroll_end());
    // The keyboard brings what it reaches into view.
    panel.active = Some(Control::App(1));
    panel.on_key(VK_LEFT.0);
    settle(&mut panel);
    assert_eq!(panel.active, Some(Control::App(0)));
    assert!(panel.scroll.value.abs() < 0.5);
    // Left and come back to, it is where it was.
    panel.on_wheel(-2.0);
    settle(&mut panel);
    let was = panel.scroll.value;
    panel.on_navigate_history(-1);
    assert_eq!(panel.page, Page::Tab(LauncherTab::Home));
    panel.on_navigate_history(1);
    assert_eq!((panel.page, panel.scroll.value), (apps, was));
    // An app slid out of the view takes no clicks.
    let first = panel.rect_of(Control::App(0)).unwrap();
    assert!(!matches!(
        panel.hit(first.cx(), first.y + 1.0),
        Some(Control::App(_))
    ));
}

#[test]
fn the_chips_sort_the_apps_and_the_files() {
    let mut panel = panel();
    let all = panel.apps.len();
    click(&mut panel, Control::Tab(LauncherTab::Apps));
    assert!(!panel.kinds.is_empty() && panel.chips.len() > 1);
    for at in 0..panel.kinds.len().min(panel.chips.len() - 1) {
        let kind = panel.kinds[at];
        click(&mut panel, Control::Chip(at + 1));
        assert!(!panel.apps.is_empty() && panel.apps.len() < all, "{kind:?}");
        for &i in &panel.apps {
            let item = &panel.catalog[i];
            assert_eq!(AppKind::of(&item.title, &item.target), Some(kind));
        }
    }
    click(&mut panel, Control::Chip(0));
    assert_eq!(panel.apps.len(), all);

    click(&mut panel, Control::Tab(LauncherTab::Files));
    let names = |panel: &LauncherPanel| -> Vec<String> {
        let titles = panel.files.iter().map(|&i| panel.catalog[i].title.clone());
        titles.collect()
    };
    assert_eq!(names(&panel).len(), panel.recents.len());
    click(&mut panel, Control::Chip(1));
    assert_eq!(names(&panel), ["foto-viagem.png"]);
    assert!(matches!(
        click(&mut panel, Control::File(0)),
        PanelAction::Close(PanelOutcome::LaunchApp(target)) if target.ends_with("foto-viagem.png")
    ));
    click(&mut panel, Control::Chip(3));
    assert_eq!(names(&panel), ["Projetos"]);
}

#[test]
fn every_action_does_something_and_those_to_see_stay_open() {
    let mut panel = panel();
    click(&mut panel, Control::Tab(LauncherTab::Actions));
    for (deed, _) in panel.plan.actions.deeds.clone() {
        let action = deed.run(&mut panel.side);
        match deed {
            Deed::Look => assert!(matches!(
                action,
                PanelAction::SetTheme(DockThemeMode::Dark)
            )),
            Deed::Focus => {
                assert!(matches!(action, PanelAction::Redraw));
                assert!(panel.side.state.dnd_enabled);
            }
            _ => assert!(matches!(action, PanelAction::Close(_)), "{deed:?}"),
        }
    }
    assert!(matches!(
        click(&mut panel, Control::Deed(Deed::Customize)),
        PanelAction::Close(PanelOutcome::SpotlightAction(SpotlightAction::OpenSettingsPage(
            shell_core::SettingsPage::Launcher
        )))
    ));
}

#[test]
fn the_clock_is_as_large_at_any_scale() {
    let text = |s: f32| super::paint::width("12:47", (false, 72.0), s);
    let once = text(1.0);
    for s in [1.5, 2.0, 3.0] {
        assert!((text(s) / s - once).abs() < once * 0.02, "{s}x: {}", text(s));
    }
}

#[test]
fn what_was_copied_can_be_cleared() {
    let mut panel = panel_with(all_cards());
    click(&mut panel, Control::Tab(LauncherTab::Clipboard));
    assert!(matches!(
        click(&mut panel, Control::ClearClips),
        PanelAction::Close(PanelOutcome::SpotlightAction(
            SpotlightAction::ClearClipboardHistory
        ))
    ));
    panel.clips.clear();
    assert!(panel.rect_of(Control::ClearClips).is_none(), "nothing to clear");
}

#[test]
fn the_side_column_works_the_pc() {
    let mut panel = panel_with(LauncherPreferences {
        size: LauncherSize::Large,
        ..all_cards()
    });
    panel.side.play(side::playing(None));
    let shown: Vec<LauncherCard> = panel.plan.cards.iter().map(|(card, _)| *card).collect();
    assert_eq!(shown, LauncherCard::ALL, "all of them fit the large one");

    let wifi = Control::Part(Part::Quick(Quick::Network));
    click(&mut panel, wifi);
    assert!(!panel.side.state.wifi_enabled);
    settle(&mut panel);
    click(&mut panel, Control::Part(Part::Play));
    assert!(!panel.side.state.media.playing);

    // The volume by the pointer, held wherever it goes, then by the arrows.
    let volume = Control::Part(Part::Level(Level::Volume));
    let track = panel.rect_of(volume).unwrap();
    panel.on_click(track.x + 8.0, track.cy());
    assert_eq!(panel.side.state.volume, 0);
    assert!(panel.drag_dirty(track.right() + 400.0, 0.0).is_dirty());
    assert_eq!(panel.side.state.volume, 100);
    panel.on_drag_end();
    assert!(!panel.drag_dirty(track.x, 0.0).is_dirty(), "let go");
    panel.point_at(Some(volume));
    panel.by_keys = true;
    panel.on_key(VK_LEFT.0);
    assert_eq!(panel.side.state.volume, 95);
    click(&mut panel, Control::Part(Part::Mute));
    assert!(panel.side.state.muted);
    settle(&mut panel);

    // Nothing playing, there is nothing to press.
    panel.side.play(MediaPlaybackState::default());
    assert!(panel.rect_of(Control::Part(Part::Play)).is_none());
    assert!(matches!(
        click(&mut panel, Control::Part(Part::Clock)),
        PanelAction::Close(PanelOutcome::SpotlightAction(_))
    ));
}

#[test]
fn a_file_opened_since_shows_up_while_it_is_open() {
    let mut panel = panel();
    let mut fresh = catalog().to_vec();
    fresh.retain(|item| item.kind != SpotlightItemKind::Clipboard);
    let at = fresh
        .iter()
        .position(|item| item.kind == SpotlightItemKind::RecentFile)
        .unwrap();
    let new = SpotlightItem {
        title: "novo.txt".into(),
        ..fresh[at].clone()
    };
    fresh.insert(at, new);
    let first = |panel: &LauncherPanel| panel.catalog[panel.recents[0]].title.clone();

    // Not under a press, but as soon as it is let go.
    let r = panel.rect_of(Control::File(0)).unwrap();
    panel.on_click(r.cx(), r.cy());
    panel.updates.put(fresh.clone().into());
    assert!(!panel.on_wake());
    assert!(matches!(panel.on_release(1.0, 1.0), PanelAction::Redraw));
    assert_eq!(first(&panel), "novo.txt");
    assert!(!panel.clips.is_empty(), "what was copied is still there");
    // The same again changes nothing.
    panel.updates.put(fresh.into());
    assert!(!panel.on_wake());
}

#[test]
fn pointing_moves_only_the_glass_and_comes_to_rest() {
    let mut panel = panel();
    settle(&mut panel);
    for at in [0, 5, 8, 2] {
        let r = panel.rect_of(Control::App(at)).unwrap();
        panel.on_hover(Some((r.cx(), r.cy())));
        assert!(panel.is_animating());
        while panel.is_animating() {
            assert!(
                !panel.animate_dirty(1.0 / 120.0).is_dirty(),
                "no text is redrawn"
            );
        }
        assert!((panel.lens[0].value - r.cx()).abs() < 0.5);
    }
    // A tab and the power button have their names under them, and nothing more to show.
    for named in [Control::Tab(LauncherTab::Files), Control::Power] {
        let r = panel.rect_of(named).unwrap();
        panel.on_hover(Some((r.cx(), r.cy())));
        assert!(panel.tip().is_none(), "{named:?}");
        while panel.is_animating() {
            assert!(!panel.animate_dirty(1.0 / 120.0).is_dirty(), "{named:?}");
        }
    }
    // The account says what it is, drawn once; gone with the pointer.
    let r = panel.rect_of(Control::Account).unwrap();
    panel.on_hover(Some((r.cx(), r.cy())));
    assert!(panel.tip().is_some());
    let drawn = |panel: &mut LauncherPanel| {
        let mut drawn = 0;
        while panel.is_animating() {
            drawn += usize::from(panel.animate_dirty(1.0 / 120.0).is_dirty());
        }
        drawn
    };
    assert_eq!(drawn(&mut panel), 1);
    panel.on_hover(None);
    assert_eq!(drawn(&mut panel), 1);
    assert!(panel.tip().is_none());
    assert!(panel.glass_fuse().unwrap().lens.lift < 0.01);
    assert!(panel.face().glow[3] < 0.01);
}

#[test]
fn the_dial_goes_to_the_time_pointed_at_and_that_is_what_starts() {
    let mut panel = panel();
    click(&mut panel, Control::Tab(LauncherTab::Actions));
    settle(&mut panel);
    assert_eq!(panel.dial.value, 5.0);
    let long = Control::Deed(Deed::Timer(25));
    let r = panel.rect_of(long).expect("a button for it");
    panel.on_hover(Some((r.cx(), r.cy())));
    assert!(panel.is_animating());
    settle(&mut panel);
    assert_eq!(panel.dial.value.round(), 25.0);
    assert!(matches!(
        click(&mut panel, long),
        PanelAction::Close(PanelOutcome::SpotlightAction(SpotlightAction::StartTimer {
            duration_ms: 1_500_000,
            ..
        }))
    ));
}

#[test]
fn the_timers_buttons_stay_large_enough_to_hit_at_every_size() {
    for size in LauncherSize::ALL {
        let mut panel = panel_with(LauncherPreferences {
            size,
            ..LauncherPreferences::default()
        });
        panel.go(Page::Tab(LauncherTab::Actions));
        settle(&mut panel);
        let (dial, name) = panel.dial_rects();
        for minutes in deeds::MINUTES {
            let r = panel.rect_of(Control::Deed(Deed::Timer(minutes))).unwrap();
            assert!(r.w.min(r.h) >= 28.0, "{size:?}: {minutes} min is {r:?}");
            assert!(r.x >= dial.right() && r.y >= name.y + 14.0, "{size:?}: {r:?} {name:?}");
        }
    }
}

#[test]
fn the_glass_on_the_chosen_chip_runs_to_the_next_one() {
    let mut panel = panel();
    click(&mut panel, Control::Tab(LauncherTab::Files));
    settle(&mut panel);
    let chosen = |panel: &LauncherPanel| {
        let face = panel.face();
        let tile = face.cards[face.count - 1];
        assert!(tile.lift > 0.9 && face.places[face.count - 1] == CardPlace::OnPage);
        (tile.center[0] - tile.half_size[0], tile.center[0] + tile.half_size[0])
    };
    let on = |panel: &LauncherPanel, at: usize| {
        let (r, (left, right)) = (panel.chips[at], chosen(panel));
        (left - r.x).abs() < 0.5 && (right - r.right()).abs() < 0.5
    };
    assert!(on(&panel, 0));
    click(&mut panel, Control::Chip(2));
    for _ in 0..8 {
        panel.animate_dirty(1.0 / 120.0);
    }
    // Its front sets off ahead of its back: on the way it is over both.
    let (left, right) = chosen(&panel);
    assert!(left < panel.chips[1].x && right > panel.chips[1].right(), "{left} {right}");
    settle(&mut panel);
    assert!(on(&panel, 2));
}

/// The name over the bar stays whole and where it is while the page under it turns.
#[test]
fn the_name_over_the_bar_does_not_turn_with_the_page() {
    let mut panel = panel();
    settle(&mut panel);
    assert_eq!(panel.face().tip, [0.0; 4], "none without the account pointed at");
    click(&mut panel, Control::Tab(LauncherTab::Files));
    let account = panel.rect_of(Control::Account).unwrap();
    panel.on_hover(Some((account.cx(), account.cy())));
    panel.animate_dirty(1.0 / 120.0);
    let face = panel.face();
    let (name, _) = panel.tip().expect("its name");
    assert!(face.slid.abs() > 1.0, "the page is still turning");
    assert!(face.tip[0] <= name.x && face.tip[1] <= name.y);
    assert!(face.tip[2] >= name.right() && face.tip[3] >= name.bottom());
}

/// What is around, what is behind the Dock and what is seen through the glass are blurred by one
/// measure, from the first frame to the last.
#[test]
fn the_whole_display_blurs_and_clears_as_one() {
    let mut panel = panel_with(LauncherPreferences {
        blur_around: true,
        ..LauncherPreferences::default()
    });
    panel.open = Spring1D::new(0.0);
    panel.open.set_target(1.0);
    let check = |panel: &LauncherPanel, last: f32, grows: bool| {
        let (face, dock) = (panel.face(), panel.pour_now());
        assert_eq!((face.blur, face.around), (dock.blur, dock.blurred));
        assert_eq!(dock.moving, !panel.open.is_settled());
        assert!(if grows { dock.blur >= last } else { dock.blur <= last }, "it wavered");
        dock.blur
    };
    let mut last = 0.0;
    while !panel.open.is_settled() {
        panel.animate_dirty(1.0 / 120.0);
        last = check(&panel, last, true);
    }
    assert!(last >= LEAST_AROUND && panel.face().around == 1.0);
    let duration = panel.on_close().expect("its own closing motion");
    for _ in 0..(duration * 120.0) as usize {
        panel.animate_dirty(1.0 / 120.0);
        last = check(&panel, last, false);
    }
    assert!(last < 1.0, "still blurred as its window goes: {last}");

    let mut plain = self::panel();
    settle(&mut plain);
    let dock = plain.pour_now();
    assert!(plain.face().around == 0.0 && dock.blurred == 0.0 && dock.blur == 0.0);
    assert_eq!(dock.blend, 0.0, "open, the two lie apart");
}

/// The two pages go by as one strip: as far apart at every moment, and never one over the other.
#[test]
fn one_page_pushes_the_other_out() {
    let mut panel = panel_with(all_cards());
    settle(&mut panel);
    let width = panel.page_rect().w;
    click(&mut panel, Control::Tab(LauncherTab::Files));
    let left = panel.page_left().expect("the page it turned away from");
    assert_eq!((left.look.shift, left.look.opacity), (0.0, 1.0));
    assert!(panel.page_left().is_none(), "only once");
    let mut was = f32::INFINITY;
    for _ in 0..8 {
        panel.animate_dirty(1.0 / 60.0);
        let face = panel.face();
        assert!(face.slid < was, "it comes from the right");
        assert!(face.slid - face.going[0] > width, "they overlap");
        assert_eq!((face.shown, face.going[1]), (1.0, 1.0), "nothing fades");
        was = face.slid;
    }
    // Turned back before it is there, both go on from where they are.
    let (slid, going) = (panel.face().slid, panel.face().going[0]);
    let speed = panel.entering.velocity;
    click(&mut panel, Control::Tab(LauncherTab::Home));
    let left = panel.page_left().expect("the page it turned away from");
    assert_eq!((left.look.shift, left.before), (slid, Some((going, 1.0))));
    assert_eq!(panel.entering.velocity, -speed, "what moves keeps moving");
    settle(&mut panel);
    assert!(panel.leaving.is_none() && panel.face().slid == 0.0);
}

/// What is scrolled fades at the ends of its view at rest and all the way through a turn.
#[test]
fn the_scrolled_fades_at_the_ends_of_its_view_while_it_turns_too() {
    let mut panel = panel_with(all_cards());
    click(&mut panel, Control::Tab(LauncherTab::Apps));
    settle(&mut panel);
    let rest = panel.face();
    assert!(rest.fades[0] == 0.0 && rest.fades[1] > 10.0, "{:?}", rest.fades);
    click(&mut panel, Control::Tab(LauncherTab::Home));
    assert_eq!(panel.face().going_fades, rest.fades);
    assert_eq!(panel.face().going_view, rest.view);
    settle(&mut panel);
    click(&mut panel, Control::Tab(LauncherTab::Apps));
    assert_eq!(panel.face().fades, rest.fades, "there from the first moment");
}

/// The blur is the Dock's own and follows what is behind, unless one was chosen.
#[test]
fn the_blur_follows_what_is_behind_unless_one_was_chosen() {
    use crate::glass_ink::Behind;
    let theme = DockTheme::light();
    let (plain, full) = (Behind::default(), Behind { detail: 0.4, ..Behind::default() });
    let blur = |dynamic: bool, behind: &Behind| {
        let mut panel = panel_with(LauncherPreferences {
            blur_dynamic: dynamic,
            blur: 0.5,
            ..LauncherPreferences::default()
        });
        panel.on_behind(behind, &theme);
        settle(&mut panel);
        panel.face().blur
    };
    assert!(blur(true, &full) > blur(true, &plain) + 4.0);
    assert!((blur(true, &plain) - theme.sheet_blur_dips(0.0)).abs() < 0.1);
    assert_eq!(blur(false, &full), blur(false, &plain));
    assert!((blur(false, &full) - MOST_BLUR * 0.5).abs() < 0.1);
}

/// The card of what is playing is glass of its cover's colour, and of nothing without one.
#[test]
fn the_playing_card_takes_the_colour_of_its_cover() {
    let mut panel = panel_with(all_cards());
    let dyed = |panel: &LauncherPanel| {
        let face = panel.face();
        (face.dye, face.dyed.iter().filter(|&&dyed| dyed > 0.0).count())
    };
    panel.side.play(side::playing(None));
    settle(&mut panel);
    assert_eq!(dyed(&panel).1, 0);
    let blue = shell_core::IconBitmap::new(8, 8, vec![0xFF1E_5BFF; 64]);
    panel.side.play(side::playing(Some(blue)));
    assert!(panel.is_animating());
    settle(&mut panel);
    let ([r, _, b, amount], cards) = dyed(&panel);
    assert!(b > 0.7 && r < 0.3 && amount == 1.0, "{r} {b} {amount}");
    assert_eq!(cards, 1);
}

/// The launcher is light glass in the light theme and dark in the dark one over anything, as a menu
/// is, so its text never changes colour; and what is behind it still shows.
#[test]
fn light_glass_is_never_dark_nor_dark_glass_light() {
    let Ok(gpu) = HeadlessMenuGpu::new() else { return };
    let size = (900, 700);
    let blank = vec![0u32; (size.0 * size.1) as usize];
    let now = [180.0, 620.0, 540.0, 62.0];
    let dock = DockGlass {
        now,
        rest: now,
        corner_radius: 18.6,
        side: DockSide::Bottom,
    };
    let mut glass = super::pour([60.0, 40.0, 780.0, 560.0], CORNER, dock, 1.0, 1.0);
    for (theme, light_text) in [(DockTheme::light(), false), (DockTheme::dark(), true)] {
        glass.fuse.light_text = light_text;
        for blur in [0.0, 1.0] {
            let face = GlassFace {
                frost: blur,
                blur: 12.0,
                shown: 1.0,
                ..GlassFace::default()
            };
            let looks = [0xFF00_0000, 0xFF14_2850, 0xFF80_8080, 0xFFFF_B060, 0xFFFF_FFFF].map(|color| {
                let desktop = vec![color; blank.len()];
                let none = Pouring::default();
                let out = scene(
                    &gpu, size, &desktop, &theme, dock, glass, Some(&face), &none, (&blank, None), 1.0,
                );
                let px = out[(300 * size.0 + 450) as usize];
                let [r, g, b] = [16, 8, 0].map(|shift| ((px >> shift) & 255) as f32 / 255.0);
                0.2126 * r + 0.7152 * g + 0.0722 * b
            });
            let within = if light_text { 0.0..=0.48 } else { 0.60..=1.0 };
            assert!(looks.iter().all(|luma| within.contains(luma)), "{light_text} {blur}: {looks:?}");
            let least = if light_text { 0.2 } else { 0.12 };
            assert!(looks[4] - looks[0] > least, "as good as opaque: {looks:?}");
        }
    }
}

/// The launcher and its Dock over one dark colour after another, and what each makes of it:
/// `MAKO_LAUNCHER_SNAPSHOT_DIR=<dir> cargo test -p platform-windows launcher_beside_dock_snapshot -- --ignored`
#[test]
#[ignore = "writes PNG snapshots for manual review"]
fn launcher_beside_dock_snapshot() {
    let Some(dir) = snapshot_dir() else { return };
    let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
    let colors: [u32; 8] = [
        0xFF0B_0B0D, 0xFF1E_1E1E, 0xFF32_3338, 0xFF12_1E3C, 0xFF3A_1640, 0xFF10_3A2C, 0xFF5A_2A12, 0xFF1F_4E79,
    ];
    for (look, theme) in [("light", DockTheme::light()), ("dark", DockTheme::dark())] {
        let mut p = panel_with(LauncherPreferences::default());
        p.side.mode = theme.mode;
        p.side.play(side::playing(Some(photo(300, 300, 0))));
        settle(&mut p);
        for (i, color) in colors.into_iter().enumerate() {
            let (size, out) = shoot_over(&gpu, &mut p, &theme, &|size| {
                vec![color; (size.0 * size.1) as usize]
            });
            write_png(&dir.join(format!("beside-{look}-{i}.png")), size, &out);
        }
    }
}

#[test]
fn the_clock_wakes_once_a_minute_and_only_where_there_is_one() {
    let panel = panel();
    let next = panel.wants_timer_ms().expect("a clock");
    assert!(next <= 60_000 + SECOND_SLACK_MS);
    let none = panel_with(LauncherPreferences {
        show_column: false,
        ..LauncherPreferences::default()
    });
    assert!(none.wants_timer_ms().is_none());
}

#[test]
fn it_opens_and_goes_back_into_the_dock_within_its_time() {
    let mut panel = panel_for(&opening(DISPLAY, 1.0, Language::EnUs), DockSide::Bottom);
    panel.open = Spring1D::new(0.0);
    panel.open.set_target(1.0);
    let frames = settle(&mut panel);
    assert!(frames < 90, "opening took {frames} frames at 120 Hz");
    let settled = panel.glass();
    assert!((settled.body.half_size[0] * 2.0 - panel.card.width as f32).abs() < 1.0);

    let duration = panel.on_close().expect("its own closing motion");
    let mut elapsed = 0.0;
    while elapsed < duration {
        panel.animate_dirty(1.0 / 120.0);
        elapsed += 1.0 / 120.0;
    }
    let gone = panel.glass().body;
    let dock_top = panel.dock_here().now[1];
    assert!(
        gone.center[1] + gone.half_size[1] > dock_top - 2.0 && gone.half_size[1] < 40.0,
        "still out of the Dock when its window goes: {gone:?}"
    );
}

// ---- Pictures to look at -----------------------------------------------------------------

fn painted(side: u32, seed: usize) -> Arc<IconBitmap> {
    // One as black as the text and one as white, which the glass must not take for letters.
    let colors = [
        (59, 130, 246), (17, 17, 17), (34, 197, 94), (168, 85, 247), (250, 250, 250),
        (20, 184, 166), (234, 179, 8), (100, 116, 139),
    ];
    let (r, g, b) = colors[seed % colors.len()];
    let half = side as f32 * 0.5;
    let mut bgra = Vec::with_capacity((side * side) as usize);
    for y in 0..side {
        for x in 0..side {
            let d = |v: u32| ((v as f32 + 0.5 - half).abs() / half * 1.06).powi(5);
            let a = ((1.0 - (d(x) + d(y))) * half * 0.6).clamp(0.0, 1.0);
            let shade = 1.12 - 0.3 * y as f32 / side as f32;
            let part = |c: i32| ((c as f32 * shade).min(255.0) * a) as u32;
            let alpha = (a * 255.0) as u32;
            bgra.push(alpha << 24 | part(r) << 16 | part(g) << 8 | part(b));
        }
    }
    Arc::new(IconBitmap::new(side, side, bgra))
}

/// A made up photo: a sky, a sun and hills.
fn photo(w: u32, h: u32, seed: usize) -> IconBitmap {
    let skies = [(232, 93, 60), (64, 120, 220), (150, 90, 210), (30, 150, 140)];
    let sky = skies[seed % skies.len()];
    let pixels = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x as f32 / w as f32, y as f32 / h as f32)))
        .map(|(u, v)| {
            let hill = 0.62 + (u * 6.0 + seed as f32).sin() * 0.09;
            let sun = ((u - 0.7).powi(2) + (v - 0.3).powi(2)).sqrt() < 0.1;
            let shade = |c: i32| {
                let c = c as f32;
                if sun {
                    250.0
                } else if v > hill {
                    c * 0.28
                } else {
                    (c * (0.7 + 0.7 * v)).min(255.0)
                }
            };
            0xFF00_0000
                | (shade(sky.0) as u32) << 16
                | (shade(sky.1) as u32) << 8
                | shade(sky.2) as u32
        })
        .collect();
    IconBitmap::new(w, h, pixels)
}

/// The files of a folder, each with a picture of its own or only an icon.
fn inside(thumbnails: &[bool]) -> Vec<files::Inside> {
    let file = |(i, &thumbnail): (usize, &bool)| {
        let picture = if thumbnail { photo(320, 200, i + 4) } else { (*painted(64, i + 5)).clone() };
        files::Inside { picture: Arc::new(picture), thumbnail }
    };
    thumbnails.iter().enumerate().map(file).collect()
}

/// Pictures for everything, as the workers would have brought them.
fn dress(panel: &mut LauncherPanel) {
    let s = panel.scale;
    for size in [panel.plan.app_icon, 30.0].map(|dip| (dip * s).round() as u32) {
        for (i, item) in panel.catalog.iter().enumerate() {
            let key = (item.target.clone(), size);
            panel.icons.insert(key, painted(size, i));
        }
    }
    panel.wallpaper = Some("wallpaper".to_owned());
    let wallpaper = FileLook {
        folder: false,
        opened_ms: 0,
        picture: Arc::new(photo(640, 360, 1)),
        thumbnail: true,
        inside: Vec::new(),
    };
    panel.looks.insert("wallpaper".to_owned(), wallpaper);
    panel.side.trash = Some(crate::recycle_bin::TrashStatus {
        is_full: true,
        item_count: 12,
        size_bytes: 1 << 20,
    });
    for (nth, &i) in panel.recents.iter().enumerate() {
        let thumbnail = nth % 3 == 1;
        let picture = if thumbnail {
            photo(320, 200, nth)
        } else {
            (*painted(96, nth + 3)).clone()
        };
        let look = FileLook {
            folder: ["Projetos", "Vídeos", "Downloads"].contains(&panel.catalog[i].title.as_str()),
            opened_ms: panel.now.1 - nth as u64 * 9 * 3_600_000,
            picture: Arc::new(picture),
            thumbnail,
            inside: match panel.catalog[i].title.as_str() {
                "Vídeos" => inside(&[true, true, true, true]),
                "Downloads" => inside(&[true, true, false]),
                "Projetos" => inside(&[false, false]),
                _ => Vec::new(),
            },
        };
        panel.looks.insert(panel.catalog[i].target.clone(), look);
    }
}

/// `panel` as it is now, over its Dock and a desktop made up.
fn shoot(
    gpu: &HeadlessMenuGpu,
    panel: &mut LauncherPanel,
    theme: &DockTheme,
    backdrop: usize,
) -> ((u32, u32), Vec<u32>) {
    shoot_over(gpu, panel, theme, &|size| desktop(backdrop, size))
}

fn shoot_over(
    gpu: &HeadlessMenuGpu,
    panel: &mut LauncherPanel,
    theme: &DockTheme,
    desktop: &dyn Fn((u32, u32)) -> Vec<u32>,
) -> ((u32, u32), Vec<u32>) {
    shoot_turning(gpu, panel, theme, desktop, None)
}

/// The same so many frames into turning to another page.
fn shoot_turning(
    gpu: &HeadlessMenuGpu,
    panel: &mut LauncherPanel,
    theme: &DockTheme,
    desktop: &dyn Fn((u32, u32)) -> Vec<u32>,
    turn: Option<(Page, usize)>,
) -> ((u32, u32), Vec<u32>) {
    let s = panel.scale;
    dress(panel);
    let around = (40.0 * s) as i32;
    let [dx, dy, dw, dh] = panel.dock.now;
    let x0 = panel.card.x.min(dx as i32) - around;
    let y0 = panel.card.y.min(dy as i32) - around;
    let x1 = panel.card.right().max((dx + dw) as i32) + around;
    let y1 = panel.card.bottom().max((dy + dh) as i32) + around / 3;
    let size = ((x1 - x0) as u32, (y1 - y0) as u32);
    let mut content = vec![0u32; (size.0 * size.1) as usize];
    let mut fonts = PanelFonts::new(s);
    let origin = [(panel.card.x - x0) as f32, (panel.card.y - y0) as f32];
    let desktop = desktop(size);
    let (cw, ch) = (panel.card.width as f32, panel.card.height as f32);
    let (ink, behind) = behind_in(&desktop, size, [origin[0], origin[1], cw, ch], theme, crate::glass_ink::SHEET);
    panel.on_behind(&behind, theme);
    panel.busy = Spring1D::new(behind.busy());
    let mut draw = |panel: &mut LauncherPanel, content: &mut Vec<u32>| {
        panel.draw(
            &mut PanelCanvas {
                buf: content,
                w: size.0 as usize,
                h: size.1 as usize,
                ox: origin[0],
                oy: origin[1],
                scale: s,
                dark: ink.light_text,
                fonts: &mut fonts,
                accent: xrgb_to_rgb(MenuPalette::for_dock_theme(theme).accent),
                ink: 1.0,
                clip: None,
                hot: Vec::new(),
            },
            None,
        );
    };
    // Mid-turn, what goes is the picture of what was drawn before.
    let going = turn.map(|(to, frames)| {
        draw(panel, &mut content);
        panel.go(to);
        let left = panel.page_left().expect("a page to turn away from");
        let at = (size.0 as usize, size.1 as usize);
        let gone = picture_of(&content, at, (origin[0], origin[1]), &left, &PagePicture::default());
        let mut whole = vec![0u32; content.len()];
        let [x, y, w, h] = gone.at;
        for row in 0..h {
            let to = (y + row) * at.0 + x;
            whole[to..to + w].copy_from_slice(&gone.pixels[row * w..][..w]);
        }
        for _ in 0..frames {
            panel.animate_dirty(1.0 / 60.0);
        }
        dress(panel);
        content.fill(0);
        whole
    });
    draw(panel, &mut content);
    let mut glass = panel.glass();
    glass.body.center = [
        glass.body.center[0] + origin[0],
        glass.body.center[1] + origin[1],
    ];
    glass.fuse = panel.glass_fuse().unwrap().moved(origin);
    glass.fuse.light_text = ink.light_text;
    let face = panel.face().moved(origin);
    let mut pouring = panel.pour_now();
    for tile in [&mut pouring.body, &mut pouring.neck] {
        tile.center[0] -= x0 as f32;
        tile.center[1] -= y0 as f32;
    }
    let mut dock = panel.dock;
    dock.now[0] -= x0 as f32;
    dock.now[1] -= y0 as f32;
    let out = scene(gpu, size, &desktop, theme, dock, glass, Some(&face), &pouring, (&content, going.as_deref()), s);
    (size, out)
}

fn canvas_over<'a>(buf: &'a mut [u32], (w, h): (usize, usize), fonts: &'a mut PanelFonts) -> PanelCanvas<'a> {
    PanelCanvas {
        buf,
        w,
        h,
        ox: 0.0,
        oy: 0.0,
        scale: 1.0,
        dark: false,
        fonts,
        accent: (10, 132, 255),
        ink: 1.0,
        clip: None,
        hot: Vec::new(),
    }
}

/// How long the launcher takes to open the first time in a process, and the next:
/// `cargo test --release -p platform-windows first_open_times -- --ignored --nocapture`
#[test]
#[ignore = "prints timings"]
fn first_open_times() {
    let (mut last, start) = (Instant::now(), Instant::now());
    let mut took = |what: &str| {
        eprintln!("{:>8.1} ms  {what}", last.elapsed().as_secs_f32() * 1000.0);
        last = Instant::now();
    };
    if std::env::var_os("MAKO_COLD").is_none() {
        crate::glass_menu::gpu::warm_driver().expect("the glass drawn once");
    }
    took("ahead, on a thread: the glass drawn once");
    let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
    took("device and glass program");
    let theme = DockTheme::light();
    for time in ["first", "second", "third"] {
        let mut p = panel();
        settle(&mut p);
        took(&format!("{time}: the launcher's contents"));
        let (w, h) = (900, 700);
        let mut content = vec![0u32; w * h];
        let mut fonts = PanelFonts::new(1.0);
        p.draw(&mut canvas_over(&mut content, (w, h), &mut fonts), None);
        took(&format!("{time}: drawn"));
        let _ = shoot_over(&gpu, &mut p, &theme, &|size| vec![0xFF60_80A0; (size.0 * size.1) as usize]);
        took(&format!("{time}: drawn again, on glass, read back"));
    }
    eprintln!("{:>8.1} ms  in all", start.elapsed().as_secs_f32() * 1000.0);
}

/// The tone reaches the launcher: next to none of it, and over a dark app light glass is nearly as
/// dark as that, and dark glass over a light page as light; with more each is its own.
#[test]
fn the_tone_goes_from_clear_glass_to_thick() {
    let Ok(gpu) = HeadlessMenuGpu::new() else { return };
    for (theme, color) in [(DockTheme::light(), 0xFF14_161A), (DockTheme::dark(), 0xFFF0_F0F0)] {
        let dark = theme.mode.is_dark();
        let looks = [0.01, 0.06, 0.12, 0.60].map(|tone| {
            let theme = theme.clone().with_tint_level(Some(tone));
            let mut p = panel();
            p.side.mode = theme.mode;
            settle(&mut p);
            let (size, out) = shoot_over(&gpu, &mut p, &theme, &|size| vec![color; (size.0 * size.1) as usize]);
            // Between the column and the page, where nothing is drawn.
            let at = (size.1 / 2 * size.0 + 52) as usize;
            let [r, g, b] = [16, 8, 0].map(|shift| ((out[at] >> shift) & 255) as f32 / 255.0);
            0.2126 * r + 0.7152 * g + 0.0722 * b
        });
        let steps = looks.map(|look| if dark { 1.0 - look } else { look });
        assert!(steps[0] < 0.30, "dark {dark}, next to no tone: {looks:?}");
        assert!(steps.windows(2).all(|two| two[1] > two[0] - 0.01), "dark {dark}: {looks:?}");
        assert!(steps[2] > steps[0] + 0.10, "dark {dark}: {looks:?}");
    }
}

/// The launcher and its Dock over a dark app and a light page at tones from clear to thick:
/// `MAKO_LAUNCHER_SNAPSHOT_DIR=<dir> cargo test -p platform-windows launcher_tone_snapshot -- --ignored`
#[test]
#[ignore = "writes PNG snapshots for manual review"]
fn launcher_tone_snapshot() {
    let Some(dir) = snapshot_dir() else { return };
    let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
    for (look, theme) in [("light", DockTheme::light()), ("dark", DockTheme::dark())] {
        for tone in [1u32, 5, 12, 50] {
            let theme = theme.clone().with_tint_level(Some(tone as f32 / 100.0));
            for (page, paper, ink) in [("app", 0xFF17_181Cu32, 0xFFC8_CCD4u32), ("page", 0xFFFF_FFFF, 0xFF20_2226)] {
                let mut p = panel_with(LauncherPreferences::default());
                p.side.mode = theme.mode;
                p.side.play(side::playing(Some(photo(300, 300, 1))));
                settle(&mut p);
                let (size, out) = shoot_over(&gpu, &mut p, &theme, &|(w, h)| {
                    (0..w * h)
                        .map(|i| {
                            let (x, y) = (i % w, i / w);
                            let letter = y % 22 < 9 && x % 340 < 250 && (x * 7 + y / 22 * 31) % 23 < 15;
                            if letter { ink } else { paper }
                        })
                        .collect()
                });
                write_png(&dir.join(format!("tone-{look}-{page}-{tone:02}.png")), size, &out);
            }
        }
    }
}

/// The launcher, its Dock and a context menu side by side, as the settings in `MAKO_DOCK_CONFIG` have
/// them: `MAKO_LAUNCHER_SNAPSHOT_DIR=<dir> cargo test -p platform-windows glass_family_snapshot -- --ignored`
#[test]
#[ignore = "writes PNG snapshots for manual review"]
fn glass_family_snapshot() {
    let Some(dir) = snapshot_dir() else { return };
    let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
    let text = std::fs::read_to_string(crate::settings::dock_config_path()).unwrap_or_default();
    let config = shell_core::DockConfig::from_json_str(&text).unwrap_or_default();
    for (look, dark) in [("light", false), ("dark", true)] {
        let mut appearance = config.appearance();
        if dark {
            appearance.glass.style = shell_core::GlassMode::fixed(shell_core::DockThemeMode::Dark);
        }
        let theme = DockTheme::from_mode(appearance.glass_mode(dark)).with_appearance(appearance, dark);
        for kind in 0..4 {
            let mut p = panel_with(LauncherPreferences::default());
            p.side.mode = theme.mode;
            p.side.play(side::playing(Some(photo(300, 300, 0))));
            settle(&mut p);
            let (size, out) = shoot(&gpu, &mut p, &theme, kind);
            write_png(&dir.join(format!("family-{look}-{kind}.png")), size, &out);
            let (size, out) = crate::glass_menu::menu_picture(&gpu, &theme, &|size| desktop(kind, size));
            write_png(&dir.join(format!("family-menu-{look}-{kind}.png")), size, &out);
        }
    }
}

/// The search field is along the top and around the panel's corner evenly; at the bottom the tabs are
/// on the left, and the account and the power button far from them on the right.
#[test]
fn the_search_is_on_top_and_the_account_across_from_the_tabs() {
    for size in LauncherSize::ALL {
        let p = panel_with(LauncherPreferences { size, ..LauncherPreferences::default() });
        let plan = &p.plan;
        let (tabs, power) = (plan.tab_bar.unwrap(), plan.power.unwrap());
        assert_eq!((plan.field.x, plan.field.y), (INSET, INSET));
        assert_eq!(plan.field.h * 0.5 + INSET, CORNER, "both round about one point");
        assert!(plan.field.bottom() < plan.page.y && plan.page.bottom() < tabs.y, "{size:?}");
        assert_eq!((tabs.x, tabs.bottom()), (FOOT_INSET, plan.h - FOOT_INSET));
        assert_eq!(power.right(), plan.w - FOOT_INSET);
        assert_eq!(tabs.h * 0.5 + FOOT_INSET, CORNER, "as round about that point too");
        let account = plan.account.unwrap();
        assert!(account.right() < power.x && account.x - tabs.right() >= 40.0, "{size:?}");
        assert!(account.w > account.h, "the name has room at {size:?}");
    }
}

/// The folder's newest files are shown, its hidden ones never.
#[test]
fn a_folder_shows_its_newest_files() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = std::env::temp_dir().join(format!("mako-inside-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("folder")).unwrap();
    assert!(files::newest_in(&dir, 64).is_empty(), "a folder is no file");
    std::fs::OpenOptions::new().write(true).create(true).truncate(true).attributes(2).open(dir.join("hidden.txt")).unwrap();
    assert!(files::newest_in(&dir, 64).is_empty());
    for i in 0..6 {
        std::fs::write(dir.join(format!("{i}.txt")), "mako").unwrap();
    }
    let inside = files::newest_in(&dir, 64).len();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(inside, 4);
}

/// An app's 32 bit twin is not on the pages, only in the search.
#[test]
fn an_app_and_its_twin_are_one() {
    let mut opening = opening(DISPLAY, 1.0, Language::PtBr);
    let names = ["Windows PowerShell", "Windows PowerShell (x86)", "Outro (x86)"];
    opening.catalog = names
        .map(|name| SpotlightItem {
            kind: SpotlightItemKind::App,
            title: name.into(),
            subtitle: String::new(),
            target: name.into(),
        })
        .into();
    let p = panel_for(&opening, DockSide::Bottom);
    let shown: Vec<&str> = p.apps.iter().map(|&i| p.catalog[i].title.as_str()).collect();
    assert_eq!(shown, ["Outro (x86)", "Windows PowerShell"]);
    assert_eq!(p.most_used.len(), 2);
}

/// The launcher with long names, an app and its 32 bit twin, and folders among the files, with the
/// column and without: `MAKO_LAUNCHER_SNAPSHOT_DIR=<dir> cargo test -p platform-windows launcher_home_snapshot -- --ignored`
#[test]
#[ignore = "writes PNG snapshots for manual review"]
fn launcher_home_snapshot() {
    let Some(dir) = snapshot_dir() else { return };
    let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
    let item = |kind, title: &str| SpotlightItem {
        kind,
        title: title.into(),
        subtitle: title.into(),
        target: format!("C:\\{title}"),
    };
    let apps = [
        "Explorador de Arquivos", "ChatGPT", "Visual Studio Code", "Windows PowerShell",
        "Windows PowerShell (x86)", "Steam", "Spotify", "Discord", "Firefox", "Blender",
        "Adobe Photoshop 2026", "Terminal", "OBS Studio", "Calculadora", "Ferramenta de Captura", "Word",
        "Excel", "Docker Desktop", "Notion", "GitKraken",
    ];
    let files = ["Vídeos", "foto-viagem.png", "Downloads", "render-final.mp4", "Projetos", "notas.txt"];
    let catalog: Arc<[SpotlightItem]> = apps
        .iter()
        .map(|name| item(SpotlightItemKind::App, name))
        .chain(files.iter().map(|name| item(SpotlightItemKind::RecentFile, name)))
        .collect();
    for (look, theme) in [("light", DockTheme::light()), ("dark", DockTheme::dark())] {
        for column in [false, true] {
            for kind in [0, 2, 3] {
                let mut opening = opening(DISPLAY, 1.0, Language::PtBr);
                opening.catalog = Arc::clone(&catalog);
                opening.preferences.show_column = column;
                let mut p = panel_for(&opening, DockSide::Bottom);
                p.side.mode = theme.mode;
                p.side.play(side::playing(Some(photo(300, 300, 0))));
                settle(&mut p);
                let (size, out) = shoot(&gpu, &mut p, &theme, kind);
                let name = if column { "column" } else { "plain" };
                write_png(&dir.join(format!("home-{look}-{name}-{kind}.png")), size, &out);
                if kind == 0 {
                    for (name, page) in [("account", Page::Account), ("leave", Page::Confirm(PowerAction::SignOut))] {
                        p.go(page);
                        settle(&mut p);
                        let (size, out) = shoot(&gpu, &mut p, &theme, kind);
                        let column = if column { "column" } else { "plain" };
                        write_png(&dir.join(format!("home-{look}-{column}-{name}.png")), size, &out);
                    }
                }
            }
        }
    }
}

/// The launcher and its Dock over a page of text with the Blur slider well up, to look at their
/// edges: `MAKO_LAUNCHER_SNAPSHOT_DIR=<dir> cargo test -p platform-windows launcher_edges_snapshot -- --ignored`
#[test]
#[ignore = "writes PNG snapshots for manual review"]
fn launcher_edges_snapshot() {
    let Some(dir) = snapshot_dir() else { return };
    let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
    for (look, theme) in [("light", DockTheme::light()), ("dark", DockTheme::dark())] {
        for blur in [1.4, 2.33] {
            let glass = shell_core::GlassProfile { blur_radius: Some(blur), ..theme.glass };
            let theme = theme.clone().with_glass(glass);
            let mut p = panel();
            p.side.mode = theme.mode;
            settle(&mut p);
            let (size, out) = shoot(&gpu, &mut p, &theme, 2);
            write_png(&dir.join(format!("edges-{look}-{:03}.png", (blur * 100.0) as u32)), size, &out);
        }
    }
}

/// The power button coming apart and running back, frame by frame, one under the other, and the bar
/// with each tab, to look at:
/// `MAKO_LAUNCHER_SNAPSHOT_DIR=<dir> cargo test -p platform-windows launcher_split_snapshot -- --ignored`
#[test]
#[ignore = "writes PNG snapshots for manual review"]
fn launcher_split_snapshot() {
    let Some(dir) = snapshot_dir() else { return };
    let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
    // The bottom of the launcher alone, `wide` of it from its right end.
    let strip = |p: &mut LauncherPanel, theme: &DockTheme, on: usize, wide: f32| {
        let ((w, h), out) = shoot(&gpu, p, theme, on);
        let around = (40.0 * p.scale) as usize;
        let foot = h as usize - around / 3 - (p.dock.now[3] + (8.0 + GAP) * p.scale) as usize;
        let (cw, ch) = ((wide * p.scale) as usize, (96.0 * p.scale) as usize);
        let left = w as usize - around - (cw.min(w as usize - around));
        let rows = (foot - ch..foot + 6).flat_map(|y| out[y * w as usize + left..][..cw].to_vec());
        (cw, rows.collect::<Vec<u32>>())
    };
    let pile = |name: String, strips: Vec<(usize, Vec<u32>)>| {
        let w = strips[0].0;
        let all: Vec<u32> = strips.into_iter().flat_map(|(_, rows)| rows).collect();
        write_png(&dir.join(format!("split-{name}.png")), (w as u32, (all.len() / w) as u32), &all);
    };
    for (look, theme) in [("light", DockTheme::light()), ("dark", DockTheme::dark())] {
        for (kind, scale) in [(0, 2.0), (2, 1.0), (3, 1.5)] {
            let display = ScreenRect::new(-9000, 0, 3840, 2160);
            let mut p = panel_for(&opening(display, scale, Language::PtBr), DockSide::Bottom);
            p.side.mode = theme.mode;
            settle(&mut p);
            // The first close enough to one another to be played.
            let every = if kind == 0 { 2 } else { 4 };
            let mut frames = Vec::new();
            for open in [true, false] {
                p.set_split(open);
                for at in 0..36 {
                    if at % every == 0 && (open || at < 28) {
                        frames.push(strip(&mut p, &theme, kind, 420.0));
                    }
                    p.animate_dirty(1.0 / 60.0);
                }
                settle(&mut p);
                frames.push(strip(&mut p, &theme, kind, 420.0));
            }
            pile(format!("{look}-{kind}-{scale}x"), frames);
        }
        for lang in Language::ALL {
            let display = ScreenRect::new(-9000, 0, 3840, 2160);
            let mut opening = opening(display, 2.0, lang);
            opening.preferences = all_cards();
            let mut p = panel_for(&opening, DockSide::Bottom);
            p.side.mode = theme.mode;
            let mut bars = Vec::new();
            for tab in LauncherTab::ALL {
                p.go(Page::Tab(tab));
                settle(&mut p);
                bars.push(strip(&mut p, &theme, 0, 1110.0));
            }
            p.by_keys = true;
            p.set_split(true);
            p.point_at(Some(Control::Choose(PowerAction::Restart)));
            p.aim_lens();
            settle(&mut p);
            bars.push(strip(&mut p, &theme, 0, 1110.0));
            pile(format!("bar-{look}-{lang:?}"), bars);
        }
    }
}

/// What a frame of the power button coming apart costs the CPU, at 200%:
/// `cargo test --release -p platform-windows split_frame_times -- --ignored --nocapture`
#[test]
#[ignore = "measures, for --release"]
fn split_frame_times() {
    let display = ScreenRect::new(-9000, 0, 3840, 2160);
    let mut p = panel_for(&opening(display, 2.0, Language::PtBr), DockSide::Bottom);
    settle(&mut p);
    dress(&mut p);
    let (w, h) = (p.card.width as usize, p.card.height as usize);
    let (mut buf, mut fonts) = (vec![0u32; w * h], PanelFonts::new(2.0));
    let room = p.split_room().unwrap();
    for open in [true, false] {
        p.set_split(open);
        let mut times = Vec::new();
        while p.is_animating() {
            let began = Instant::now();
            p.animate_dirty(1.0 / 120.0);
            for row in room.y as usize..room.bottom() as usize {
                buf[row * w + room.x as usize..row * w + room.right() as usize].fill(0);
            }
            let mut canvas = canvas_over(&mut buf, (w, h), &mut fonts);
            canvas.scale = 2.0;
            canvas.clip = Some([room.x, room.y, room.right(), room.bottom()]);
            p.draw(&mut canvas, None);
            times.push(began.elapsed().as_secs_f32() * 1000.0);
        }
        times.sort_by(f32::total_cmp);
        println!("open {open}: {} frames, {:.2} ms median, {:.2} ms worst", times.len(), times[times.len() / 2], times[times.len() - 1]);
    }
}

/// A page turning into another, frame by frame, to look at:
/// `MAKO_LAUNCHER_SNAPSHOT_DIR=<dir> cargo test -p platform-windows launcher_turn_snapshot -- --ignored`
#[test]
#[ignore = "writes PNG snapshots for manual review"]
fn launcher_turn_snapshot() {
    let Some(dir) = snapshot_dir() else { return };
    let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
    for (look, theme) in [("light", DockTheme::light()), ("dark", DockTheme::dark())] {
        for frames in [0, 4, 8, 12, 60] {
            let mut p = panel();
            p.side.mode = theme.mode;
            p.side.play(side::playing(Some(photo(300, 300, 1))));
            p.go(Page::Tab(LauncherTab::Apps));
            p.scroll_to(60.0);
            settle(&mut p);
            let turn = Some((Page::Tab(LauncherTab::Files), frames));
            let (size, out) = shoot_turning(&gpu, &mut p, &theme, &|size| desktop(0, size), turn);
            write_png(&dir.join(format!("turn-{look}-{frames:02}.png")), size, &out);
        }
    }
}

/// The card of what is playing with one cover after another, to look at.
#[test]
#[ignore = "writes PNG snapshots for manual review"]
fn launcher_player_snapshot() {
    let Some(dir) = snapshot_dir() else { return };
    let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
    let covers = [0xFF1E_5BFF, 0xFFE0_2030, 0xFFFF_C800, 0xFF80_30C0, 0xFF60_6060];
    for (look, theme) in [("light", DockTheme::light()), ("dark", DockTheme::dark())] {
        for (i, &color) in covers.iter().enumerate() {
            let mut p = panel();
            p.side.mode = theme.mode;
            let cover = shell_core::IconBitmap::new(64, 64, vec![color; 64 * 64]);
            p.side.play(side::playing(Some(cover)));
            settle(&mut p);
            let (size, out) = shoot(&gpu, &mut p, &theme, i % 4);
            write_png(&dir.join(format!("player-{look}-{i}.png")), size, &out);
        }
    }
}

/// The launcher's pages to look at:
/// `MAKO_LAUNCHER_SNAPSHOT_DIR=<dir> cargo test -p platform-windows launcher_pages_snapshot -- --ignored`
#[test]
#[ignore = "writes PNG snapshots for manual review"]
fn launcher_pages_snapshot() {
    let Some(dir) = snapshot_dir() else { return };
    let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
    let shot = |name: String, panel: &mut LauncherPanel, theme: &DockTheme, on: usize| {
        let (size, out) = shoot(&gpu, panel, theme, on);
        write_png(&dir.join(format!("page-{name}.png")), size, &out);
    };
    let save = |name: String, panel: &mut LauncherPanel, theme: &DockTheme, on: usize| {
        if let Some(r) = panel.active.and_then(|active| panel.rect_of(active)) {
            let active = panel.active;
            panel.on_hover(Some((r.cx(), r.cy())));
            panel.point_at(active);
        }
        panel.aim_lens();
        settle(panel);
        shot(name, panel, theme, on);
    };
    let tab = Page::Tab;
    for (look, theme) in [("light", DockTheme::light()), ("dark", DockTheme::dark())] {
        let mut p = panel();
        p.side.mode = theme.mode;
        p.side.play(side::playing(Some(photo(300, 300, 0))));
        p.active = Some(Control::App(1));
        save(format!("{look}-home"), &mut p, &theme, 0);
        p.go(tab(LauncherTab::Apps));
        p.active = Some(Control::App(9));
        p.scroll_to(60.0);
        save(format!("{look}-apps"), &mut p, &theme, 2);
        p.go(tab(LauncherTab::Files));
        p.active = Some(Control::File(1));
        save(format!("{look}-files"), &mut p, &theme, 0);
        p.go(tab(LauncherTab::Actions));
        p.active = Some(Control::Deed(Deed::Capture));
        save(format!("{look}-actions"), &mut p, &theme, 1);
        p.go(tab(LauncherTab::Clipboard));
        p.active = Some(Control::Tab(LauncherTab::Files));
        save(format!("{look}-clipboard"), &mut p, &theme, 0);
        p.set_split(true);
        settle(&mut p);
        p.active = Some(Control::Choose(PowerAction::Restart));
        save(format!("{look}-power"), &mut p, &theme, 1);
        p.go(Page::Confirm(PowerAction::ShutDown));
        save(format!("{look}-confirm"), &mut p, &theme, 0);
        p.go(tab(LauncherTab::Home));
        type_in(&mut p, "ca");
        save(format!("{look}-search"), &mut p, &theme, 0);
        type_in(&mut p, "zzqq");
        save(format!("{look}-nothing"), &mut p, &theme, 0);

        let mut opening = opening(DISPLAY, 1.0, Language::EnUs);
        opening.preferences = LauncherPreferences {
            size: LauncherSize::Large,
            ..all_cards()
        };
        let mut p = panel_for(&opening, DockSide::Left);
        let today = p.now.0.date;
        plan_meeting(&mut p, today);
        save(format!("{look}-large-cards"), &mut p, &theme, 0);
    }
    // Over a dark photo, as blurred as it comes and next to not at all.
    for (look, theme) in [("light", DockTheme::light()), ("dark", DockTheme::dark())] {
        for blur in [0.0, LauncherPreferences::DEFAULT_BLUR, 1.0] {
            let preferences = LauncherPreferences {
                blur,
                blur_dynamic: false,
                ..LauncherPreferences::default()
            };
            let mut p = panel_with(preferences);
            p.side.mode = theme.mode;
            let name = format!("{look}-night-{:03}", (blur * 100.0) as u32);
            save(name, &mut p, &theme, 3);
        }
    }
    for (look, theme) in [("light", DockTheme::light()), ("dark", DockTheme::dark())] {
        let around = LauncherPreferences {
            blur_around: true,
            ..LauncherPreferences::default()
        };
        let mut p = panel_with(around);
        settle(&mut p);
        p.go(tab(LauncherTab::Actions));
        p.side.mode = theme.mode;
        p.side.state.dnd_enabled = theme.mode.is_dark();
        p.side.settle_quick();
        p.active = Some(Control::Deed(Deed::Timer(25)));
        p.dial.set_target(25.0);
        save(format!("{look}-night-actions"), &mut p, &theme, 3);
        p.go(tab(LauncherTab::Apps));
        save(format!("{look}-night-apps"), &mut p, &theme, 3);
        // The page turning under a name that stays.
        p.go(tab(LauncherTab::Files));
        p.active = Some(Control::Tab(LauncherTab::Apps));
        for _ in 0..5 {
            p.animate_dirty(1.0 / 60.0);
        }
        shot(format!("{look}-night-turning"), &mut p, &theme, 3);
    }
    let light = DockTheme::light();
    // On its way out with all the display blurring, and open under a Dock grown by the pointer.
    for (look, theme) in [("light", DockTheme::light()), ("dark", DockTheme::dark())] {
        for open in [0.15, 0.3, 0.45, 0.6, 0.8] {
            let mut p = panel_with(LauncherPreferences {
                blur_around: true,
                ..LauncherPreferences::default()
            });
            p.side.mode = theme.mode;
            settle(&mut p);
            p.open = Spring1D::new(open);
            shot(format!("{look}-pour-{:02}", (open * 100.0) as u32), &mut p, &theme, 3);
        }
        let mut p = panel();
        p.side.mode = theme.mode;
        p.side.play(side::playing(Some(photo(300, 300, 0))));
        p.dock.now[1] -= 34.0;
        p.dock.now[3] += 34.0;
        p.dock_until = Instant::now();
        save(format!("{look}-grown"), &mut p, &theme, 3);
    }
    let mut narrow = panel_for(&opening(ScreenRect::new(-9000, 0, 600, 760), 1.0, Language::PtBr), DockSide::Bottom);
    narrow.go(tab(LauncherTab::Actions));
    save("light-narrow-actions".into(), &mut narrow, &light, 0);
    let mut small = panel_with(LauncherPreferences {
        size: LauncherSize::Compact,
        ..LauncherPreferences::default()
    });
    small.go(tab(LauncherTab::Actions));
    save("light-compact-actions".into(), &mut small, &light, 0);
    let compact = LauncherPreferences {
        size: LauncherSize::Compact,
        ..LauncherPreferences::default()
    };
    save("light-compact".into(), &mut panel_with(compact), &light, 0);
    let bare = LauncherPreferences {
        show_column: false,
        show_recent_files: false,
        ..LauncherPreferences::default()
    };
    save("light-bare".into(), &mut panel_with(bare), &light, 0);
    for (name, blur) in [("0", 0.0), ("100", 1.0)] {
        let preferences = LauncherPreferences {
            blur,
            blur_around: blur > 0.5,
            ..LauncherPreferences::default()
        };
        save(format!("light-blur-{name}"), &mut panel_with(preferences), &light, 2);
    }
    for scale in [1.5, 2.0] {
        let display = ScreenRect::new(-9000, 0, 3840, 2160);
        let mut p = panel_for(&opening(display, scale, Language::EnUs), DockSide::Bottom);
        p.active = Some(Control::App(0));
        save(format!("light-{scale}x"), &mut p, &light, 0);
    }
    let small = ScreenRect::new(-9000, 0, 1280, 620);
    let mut p = panel_for(&opening(small, 1.0, Language::PtBr), DockSide::Bottom);
    save("light-small".into(), &mut p, &light, 0);
    let mut none = opening(DISPLAY, 1.0, Language::PtBr);
    none.catalog = Arc::from(Vec::new());
    none.control_center = ControlCenterState::default();
    save("light-empty".into(), &mut panel_for(&none, DockSide::Bottom), &light, 0);

    // A tab on its way to another.
    let mut p = panel();
    settle(&mut p);
    p.go(tab(LauncherTab::Actions));
    for frame in 0..12 {
        p.animate_dirty(1.0 / 60.0);
        if frame % 2 == 0 {
            shot(format!("turn-{frame:02}"), &mut p, &light, 0);
        }
    }
}

fn plan_meeting(panel: &mut LauncherPanel, today: Date) {
    let calendar = panel.calendar.calendars.first().map_or(0, |own| own.id);
    let event = |id, title: &str, days: i64, minute: i64| {
        let start = today.add_days(days).midnight().add_minutes(minute);
        Event {
            id,
            calendar,
            title: title.into(),
            start,
            end: start.add_minutes(60),
            ..Event::default()
        }
    };
    panel.calendar.events = vec![
        event(901, "Project review", 1, 9 * 60),
        event(902, "Dentist", 2, 15 * 60 + 30),
    ];
    let (calendar, runtime) = (panel.calendar.clone(), panel.runtime.clone());
    panel.side.look_ahead(&calendar, &runtime, panel.now);
}

#[test]
fn right_click_on_app_and_file_opens_localized_context_menu() {
    let mut p = panel();
    let app_r = p.rect_of(Control::App(0)).expect("app tile exists");
    match p.on_right_click(app_r.cx(), app_r.cy()) {
        PanelAction::ContextMenu { entries, .. } => {
            let ids: Vec<u32> = entries
                .iter()
                .filter_map(|e| match e {
                    GlassMenuEntry::Item { id, .. } => Some(*id),
                    _ => None,
                })
                .collect();
            assert_eq!(
                ids,
                vec![
                    LAUNCHER_CTX_OPEN,
                    LAUNCHER_CTX_OPEN_IN_FINDER,
                    LAUNCHER_CTX_COPY_PATH,
                    LAUNCHER_CTX_REVEAL_EXPLORER,
                ]
            );
        }
        _ => panic!("right-clicking an app tile must open a context menu"),
    }
    assert!(matches!(
        p.on_context_menu(LAUNCHER_CTX_OPEN_IN_FINDER),
        PanelAction::Close(PanelOutcome::OpenFinderFolder(ref dir)) if dir == r"C:\Apps"
    ));

    // Copy Path keeps the launcher open.
    assert!(matches!(
        p.on_right_click(app_r.cx(), app_r.cy()),
        PanelAction::ContextMenu { .. }
    ));
    assert!(matches!(p.on_context_menu(LAUNCHER_CTX_COPY_PATH), PanelAction::None));

    // Recent file context menu launches the file on Open.
    let file_r = p.rect_of(Control::File(0)).expect("recent file exists");
    assert!(matches!(
        p.on_right_click(file_r.cx(), file_r.cy()),
        PanelAction::ContextMenu { .. }
    ));
    assert!(matches!(
        p.on_context_menu(LAUNCHER_CTX_OPEN),
        PanelAction::Close(PanelOutcome::LaunchApp(ref target)) if target.starts_with(r"C:\Docs\")
    ));
}
