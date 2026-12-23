//! What each `LauncherStyle` does of its own; what they all do is in `panel_tests.rs`.

use super::super::paint::cut_middle;
use super::super::plan::{ALONE_BAR_H, ALONE_W, CALM_CORNER, CALM_INSET, SIDE_CORNER, SIDE_INSET};
use super::*;

fn styled(style: LauncherStyle) -> LauncherPanel {
    let mut panel = panel_with(LauncherPreferences { style, ..all_cards() });
    settle(&mut panel);
    panel
}

fn closes(action: PanelAction) -> bool {
    matches!(action, PanelAction::Close(PanelOutcome::Closed))
}

#[test]
fn the_bar_has_everything_in_one_row_around_the_corner() {
    for size in LauncherSize::ALL {
        let style = LauncherStyle::Bar;
        let p = panel_with(LauncherPreferences { size, style, ..all_cards() });
        let plan = &p.plan;
        let (tabs, power, account) = (plan.tab_bar.unwrap(), plan.power.unwrap(), plan.account.unwrap());
        for r in [plan.field, power, account] {
            assert_eq!((r.y, r.h), (tabs.y, tabs.h), "{size:?}");
        }
        assert_eq!((tabs.x, power.right()), (CALM_INSET, plan.w - CALM_INSET));
        assert_eq!(tabs.h * 0.5 + CALM_INSET, CALM_CORNER, "round about the corner's own point");
        assert!(tabs.right() < plan.field.x && plan.field.right() < account.x && account.right() < power.x);
        assert!(plan.page.y > tabs.bottom() && plan.page.bottom() <= plan.h - CALM_INSET + 0.01);
        // The drops come out between the field and the button.
        let drops = p.split.room(p.px(power), 1.0);
        let first = p.split.place(0, p.px(power), 1.0);
        assert!(plan.field.right() <= first.x && drops.right() <= plan.w, "{size:?}");
        // Nothing is left of what was along the bottom, so the page is as tall in a lower panel.
        let classic = panel_with(LauncherPreferences { size, ..all_cards() });
        assert!(plan.h < classic.plan.h && plan.page.h >= classic.plan.page.h - 1.0, "{size:?}");
    }
}

#[test]
fn the_sidebar_lists_the_tabs_and_has_the_account_at_its_foot() {
    let mut p = styled(LauncherStyle::Sidebar);
    let side = p.plan.side.unwrap();
    assert_eq!((side.x, side.y, side.bottom()), (SIDE_INSET, SIDE_INSET, p.plan.h - SIDE_INSET));
    assert_eq!(SIDE_CORNER + SIDE_INSET, CALM_CORNER, "one corner within the other");
    let rows: Vec<UiRect> = p.plan.tabs.iter().map(|&(_, r)| r).collect();
    assert_eq!(rows.len(), LauncherTab::ALL.len());
    assert!(rows.windows(2).all(|two| two[0].x == two[1].x && two[0].bottom() < two[1].y));
    let (account, power) = (p.plan.account.unwrap(), p.plan.power.unwrap());
    for r in rows.iter().chain([&account, &power]) {
        assert!(r.x > side.x && r.right() < side.right() && r.y > side.y && r.bottom() < side.bottom());
    }
    assert!(rows.last().unwrap().bottom() < account.y && p.plan.field.x > side.right());
    assert!(p.plan.cards.iter().all(|(_, r)| r.x > side.right()));
    // The drop under the chosen one goes down with it, and is whole again there.
    click(&mut p, Control::Tab(LauncherTab::Files));
    settle(&mut p);
    let (there, drop) = (p.rect_of(Control::Tab(LauncherTab::Files)).unwrap(), p.face().drop);
    assert!((drop.lead[1] - there.cy()).abs() < 0.5 && (drop.lead[3] * 2.0 - there.h).abs() < 0.5);
    assert_eq!(drop.lead, drop.tail);
    // Up and down go from one to the next.
    p.point_at(Some(Control::Tab(LauncherTab::Files)));
    p.on_key(VK_DOWN.0);
    let next = LauncherTab::ALL.iter().position(|&tab| tab == LauncherTab::Files).unwrap() + 1;
    assert_eq!(p.active, Some(Control::Tab(p.choice.tabs[next])));
}

#[test]
fn spotlight_is_a_bar_that_grows_with_what_it_shows() {
    let mut p = styled(LauncherStyle::Spotlight);
    let bar = |p: &LauncherPanel| {
        let pane = p.pane();
        assert_eq!((pane.w, pane.h, pane.y), (ALONE_W, ALONE_BAR_H, 0.0));
        assert!((pane.cx() - p.card.width as f32 * 0.5).abs() < 0.01, "in the middle");
    };
    bar(&p);
    let glass = p.glass_body().unwrap();
    assert_eq!(glass.half_size, [ALONE_W * 0.5, ALONE_BAR_H * 0.5]);
    assert_eq!(glass.radius, ALONE_BAR_H * 0.5, "its ends are round");
    assert!(p.plan.cards.is_empty() && p.plan.account.is_none() && p.plan.power.is_none());

    // It grows by as much as there is to show, and no wider.
    type_in(&mut p, "st");
    assert!(p.is_animating());
    settle(&mut p);
    let found = p.results.len();
    assert!(found > 2);
    let pane = p.pane();
    assert_eq!(pane.w, ALONE_W);
    let last = p.result_rect(found - 1);
    assert!(last.bottom() < pane.bottom() && pane.bottom() - last.bottom() < 24.0);
    assert!(last.x > pane.x && last.right() < pane.right());
    assert_eq!(p.active, Some(Control::Result(0)));
    // Nothing found has a line that says so.
    type_in(&mut p, "zzqx");
    settle(&mut p);
    assert!(p.results.is_empty() && p.pane().h > ALONE_BAR_H + 60.0);
    p.on_key(VK_ESCAPE.0);
    settle(&mut p);
    bar(&p);

    // A page takes all the room there is, and Esc leads back to the bar before it closes.
    click(&mut p, Control::Tab(LauncherTab::Apps));
    settle(&mut p);
    assert_eq!((p.pane().w, p.pane().h), (p.plan.w, p.plan.h));
    assert_eq!(p.page, Page::Tab(LauncherTab::Apps));
    assert!(!closes(p.on_key(VK_ESCAPE.0)));
    settle(&mut p);
    bar(&p);
    assert!(closes(p.on_key(VK_ESCAPE.0)));
}

/// On a page the bar has a way back and a menu of the pages, and no tabs, as the Mac's has.
#[test]
fn by_itself_a_page_has_a_way_back_and_a_menu_of_the_others() {
    for style in [LauncherStyle::Spotlight, LauncherStyle::Tahoe] {
        let mut p = styled(style);
        p.go(Page::Tab(LauncherTab::Apps));
        settle(&mut p);
        assert!(p.controls().iter().all(|(control, _)| !matches!(control, Control::Tab(_))));
        assert_eq!(p.face().drop.alpha, 0.0, "no tab to lie on");
        let PanelAction::ContextMenu { x, y, entries } = click(&mut p, Control::Pages) else {
            panic!("it opens a menu");
        };
        assert!(p.pane().contains(x, y));
        let marked = entries.iter().map(|entry| match entry {
            GlassMenuEntry::Item { checked, enabled: true, .. } => *checked,
            _ => panic!("only pages"),
        });
        assert_eq!(marked.collect::<Vec<_>>(), [true, false, false, false]);
        p.on_context_menu(LAUNCHER_CTX_PAGE + 1);
        assert_eq!(p.page, Page::Tab(p.choice.tabs[1]));
        settle(&mut p);
        // Picking what is open already, or nothing that is there, changes nothing.
        for id in [LAUNCHER_CTX_PAGE + 1, LAUNCHER_CTX_PAGE + 9, LAUNCHER_CTX_OPEN] {
            click(&mut p, Control::Pages);
            assert!(matches!(p.on_context_menu(id), PanelAction::None));
        }
        assert_eq!(p.page, Page::Tab(p.choice.tabs[1]));
        // The way back leads to the bar, whatever is typed there.
        type_in(&mut p, "st");
        click(&mut p, Control::Back);
        settle(&mut p);
        assert!(p.on_bar() && !p.searching() && p.query.is_empty());
        assert_eq!((p.pane().w, p.pane().h), (ALONE_W, ALONE_BAR_H));
        assert!(closes(p.on_key(VK_ESCAPE.0)));
    }
}

/// The bar is only a field until the pointer is on it, or the keyboard on a tab.
#[test]
fn the_bars_tabs_come_with_the_pointer() {
    let mut p = styled(LauncherStyle::Spotlight);
    assert_eq!(p.tabs_in.value, 0.0);
    let pane = p.pane();
    p.on_hover(Some((pane.x + 90.0, pane.cy())));
    assert!(p.is_animating());
    settle(&mut p);
    assert_eq!(p.tabs_in.value, 1.0);
    p.on_hover(Some((pane.cx(), pane.bottom() + 60.0)));
    settle(&mut p);
    assert_eq!(p.tabs_in.value, 0.0, "beside it is not on it");
    p.on_key(VK_TAB.0);
    settle(&mut p);
    assert!(matches!(p.active, Some(Control::Tab(_))) && p.tabs_in.value == 1.0);
    type_in(&mut p, "st");
    settle(&mut p);
    assert_eq!(p.tabs_in.value, 0.0, "the results have the room");
    assert!(p.controls().iter().all(|(control, _)| !matches!(control, Control::Tab(_))));
}

/// Looked for among the apps, apps are found as they are shown there; elsewhere in a list.
#[test]
fn apps_looked_for_among_them_are_shown_as_there() {
    let mut p = styled(LauncherStyle::Tahoe);
    let (grid, _) = p.cells().unwrap();
    let column = p.px(grid.cell(1)).x;
    type_in(&mut p, "s");
    settle(&mut p);
    let (_, tiles) = p.found_tiles();
    assert!(tiles > 1 && p.results.len() > tiles, "{tiles} of {}", p.results.len());
    let own = |entry: &SpotlightEntry| entry.kind == SpotlightItemKind::App;
    assert!(p.results[..tiles].iter().all(own) && !p.results[tiles..].iter().any(own));
    let (first, second) = (p.result_rect(0), p.result_rect(1));
    assert!(first.y == second.y && second.x == column, "in the columns of the page");
    let (tile, row) = (p.result_rect(tiles - 1), p.result_rect(tiles));
    assert!(row.y >= tile.bottom() - 0.01 && row.w > 4.0 * tile.w);
    assert!(p.result_rect(p.results.len() - 1).bottom() <= p.pane().bottom());
    // The first is marked, around its picture; the arrows go along them and down to the list.
    let (mark, _) = p.lens_target().unwrap();
    assert!(mark.w < first.w && mark.cx() == first.cx() && mark.w == mark.h);
    p.on_key(VK_DOWN.0);
    assert!(matches!(p.active, Some(Control::Result(at)) if at > 0));
    p.go(Page::Tab(LauncherTab::Files));
    type_in(&mut p, "s");
    assert_eq!(p.found_tiles().1, 0);
}

#[test]
fn a_click_beside_the_bar_closes_it() {
    let mut p = styled(LauncherStyle::Spotlight);
    let pane = p.pane();
    assert!(!closes(p.on_click(pane.x + 80.0, pane.cy())), "in the field");
    assert!(p.selecting);
    p.on_drag_end();
    assert!(closes(p.on_click(pane.cx(), pane.bottom() + 40.0)));
    assert!(closes(p.on_click(pane.x - 20.0, pane.cy())));
    // Grown, the same places are its own.
    click(&mut p, Control::Tab(LauncherTab::Files));
    settle(&mut p);
    assert!(!closes(p.on_click(pane.cx(), pane.bottom() + 40.0)));
    // The others are as large as their cards.
    for style in [LauncherStyle::Classic, LauncherStyle::Bar, LauncherStyle::Sidebar] {
        let mut p = styled(style);
        let pane = p.pane();
        assert_eq!((pane.w, pane.h), (p.card.width as f32, p.card.height as f32));
        assert!(!closes(p.on_click(2.0, 2.0)));
    }
}

#[test]
fn tahoe_opens_on_the_apps_the_ones_used_most_before_them_all() {
    let mut p = styled(LauncherStyle::Tahoe);
    assert_eq!(p.page, Page::Tab(LauncherTab::Apps));
    let row = p.plan.apps.cols;
    assert_eq!((row, p.suggested), (7, 7));
    let names = |p: &LauncherPanel| -> Vec<String> {
        p.apps[p.suggested..].iter().map(|&i| fold_latin_lower(&p.catalog[i].title)).collect()
    };
    let all = names(&p);
    assert!(all.is_sorted() && all.len() == p.apps.len() - row, "then every one by name");
    let (grid, count) = p.cells().unwrap();
    let (last_used, first) = (grid.cell(row - 1), grid.cell(row));
    assert_eq!(first.x, grid.cell(0).x);
    assert!(first.y - last_used.bottom() > 10.0, "a line has room between the two");
    // As measured on the Mac: the middles of the icons in those rows.
    let middle = |cell: UiRect| cell.y + 9.0 + p.plan.app_icon * 0.5;
    assert!((middle(last_used) - 150.0).abs() < 1.0 && (middle(first) - 267.0).abs() < 1.0);
    // The last one is reached.
    p.scroll_to(f32::MAX);
    settle(&mut p);
    let last = p.rect_of(Control::App(count - 1)).unwrap();
    assert!(last.bottom() <= p.pane().bottom() && last.bottom() > p.pane().bottom() - 40.0);
    // Of one kind there are none before the others; pressed again its category is let go of.
    assert_eq!(p.chosen_chip(), None, "none is chosen, and none is there for them all");
    assert_eq!(p.chips.len(), p.kinds.len());
    click(&mut p, Control::Chip(1));
    assert_eq!((p.suggested, p.chosen_chip(), p.kind), (0, Some(1), Some(p.kinds[1])));
    assert!(names(&p).is_sorted());
    settle(&mut p);
    click(&mut p, Control::Chip(1));
    assert_eq!((p.suggested, p.chosen_chip(), p.kind), (7, None, None));
    settle(&mut p);
    let lifted = p.raised().iter().filter(|card| card.lift > 0.0).count();
    assert_eq!(lifted, 0);
    // Looking for something keeps its size, and Esc closes from its first page.
    let size = (p.pane().w, p.pane().h);
    type_in(&mut p, "st");
    settle(&mut p);
    assert_eq!((p.pane().w, p.pane().h), size);
    p.on_key(VK_ESCAPE.0);
    assert!(closes(p.on_key(VK_ESCAPE.0)));
}

/// The two by themselves have the apps whatever the tabs are, and no first page of their own.
#[test]
fn by_itself_it_always_has_the_apps() {
    for style in [LauncherStyle::Spotlight, LauncherStyle::Tahoe] {
        let mut bare = LauncherPreferences { style, ..LauncherPreferences::default() };
        for at in (1..LauncherTab::ALL.len()).rev() {
            bare.put_tab(at, None);
        }
        let mut p = panel_with(bare);
        assert_eq!(p.choice.tabs, [LauncherTab::Apps]);
        p.step_tab(false);
        assert_eq!(p.page, Page::Tab(LauncherTab::Apps));
        let p = styled(style);
        assert!(!p.choice.tabs.contains(&LauncherTab::Home) && p.choice.tabs.len() == 4);
    }
}

/// Every style comes to rest on each of its pages, and asks for no frame after that.
#[test]
fn every_style_rests_on_every_page() {
    for style in LauncherStyle::ALL {
        let mut p = styled(style);
        let tabs = p.choice.tabs.clone();
        for tab in tabs {
            p.go(Page::Tab(tab));
            settle(&mut p);
            p.on_hover(Some((300.0, 200.0)));
            settle(&mut p);
            type_in(&mut p, "st");
            settle(&mut p);
            p.on_key(VK_ESCAPE.0);
            settle(&mut p);
            assert!(!p.is_animating() && p.wants_timer_ms().is_none() == p.plan.cards.is_empty());
        }
        // Without animations it is there at once.
        p.animated = false;
        p.go(Page::Tab(p.choice.tabs[1]));
        assert!(p.grown.iter().all(Spring1D::is_settled), "{style:?}");
    }
}

/// All of them have the glass of the Mac's Spotlight, blurred as that is unless one asks for more or
/// for less.
#[test]
fn every_style_has_the_macs_glass() {
    for style in LauncherStyle::ALL {
        for (dynamic, blur) in [(true, 0.0), (false, 0.0), (false, 1.0)] {
            let preferences = LauncherPreferences { style, blur, blur_dynamic: dynamic, ..all_cards() };
            let mut p = panel_with(preferences);
            settle(&mut p);
            let face = p.face();
            assert_eq!((face.calm, face.frost), (1.0, 1.0), "{style:?}");
            let as_set = (blur * MOST_BLUR).max(LEAST_BLUR);
            assert_eq!(face.blur, if dynamic { OWN_BLUR } else { as_set }, "{style:?}");
        }
    }
}

/// One by itself leaves the Dock alone, but for the blur they share.
#[test]
fn by_itself_it_is_not_joined_to_the_dock() {
    for style in LauncherStyle::ALL {
        let mut p = styled(style);
        let (glass, dock) = (p.glass(), p.pour_now());
        assert_eq!(p.on_close().is_none(), style.floats(), "it fades out where it is");
        if style.floats() {
            assert!(!p.morphs_open());
            assert!((glass.fuse.dock.center[1] - glass.body.center[1]).abs() > 10_000.0);
            assert_eq!((dock.body, dock.neck, dock.blend), (GlassTile::default(), GlassTile::default(), 0.0));
        } else {
            assert!(p.morphs_open() && dock.body != GlassTile::default());
        }
    }
}

/// What has only an icon says what it is while it is pointed at.
#[test]
fn icons_alone_are_named() {
    let words = settings_words();
    let mut p = styled(LauncherStyle::Bar);
    for tab in LauncherTab::ALL {
        p.point_at(Some(Control::Tab(tab)));
        let (r, name) = p.tip().expect("a tab's name");
        assert_eq!(name, tab.label(words));
        let button = p.rect_of(Control::Tab(tab)).unwrap();
        assert!(r.y >= button.bottom() && r.x >= 0.0 && r.right() <= p.plan.w, "{r:?}");
    }
    for style in [LauncherStyle::Bar, LauncherStyle::Sidebar] {
        let mut p = styled(style);
        p.point_at(Some(Control::Power));
        assert!(p.tip().is_some());
        click(&mut p, Control::Power);
        settle(&mut p);
        assert!(p.tip().is_none(), "split, it only closes what came out");
        for choice in POWER_CHOICES {
            p.point_at(Some(choice));
            let (r, _) = p.tip().expect("a drop's name");
            assert!(r.x >= 0.0 && r.right() <= p.plan.w && r.y >= 0.0 && r.bottom() <= p.plan.h);
        }
    }
    // What says its own name needs no other.
    let mut p = styled(LauncherStyle::Classic);
    for control in [Control::Tab(LauncherTab::Apps), Control::Power] {
        p.point_at(Some(control));
        assert!(p.tip().is_none());
    }
}

fn settings_words() -> &'static shell_core::i18n::SettingsStrings {
    shell_core::i18n::settings_strings(Language::PtBr)
}

/// Every kind of app and of file has room in every language, and the tabs in the sidebar.
#[test]
fn every_name_has_room_in_every_language() {
    for lang in Language::ALL {
        for style in LauncherStyle::ALL {
            let mut opening = opening(DISPLAY, 1.0, lang);
            opening.preferences = LauncherPreferences { style, ..all_cards() };
            let mut p = panel_for(&opening, DockSide::Bottom);
            if style.floats() {
                for tab in [LauncherTab::Apps, LauncherTab::Files] {
                    p.go(Page::Tab(tab));
                    assert_eq!(p.chips.len(), p.chip_names().len(), "{lang:?} {style:?} {tab:?}");
                    let (first, last) = (p.chips[0], p.chips[p.chips.len() - 1]);
                    let page = p.page_rect();
                    assert!((first.x - page.x).abs() < 1.0 && last.right() < page.right() + 1.0);
                    let apart = p.chips.windows(2).all(|two| (two[1].x - two[0].right() - 8.0).abs() < 0.01);
                    assert!(apart, "{lang:?} {style:?} {tab:?}");
                }
            }
            if style == LauncherStyle::Sidebar {
                for (name, room) in p.side_names() {
                    let wide = width(name, (false, 13.0), 1.0);
                    assert!(wide <= room, "{lang:?}: {name} is {wide} in {room}");
                }
            }
        }
    }
}

#[test]
fn a_long_file_name_keeps_its_ending() {
    let font = (true, 12.0);
    let long = "Relatório final da reunião de quinta-feira.docx";
    let cut = cut_middle(long, font, 1.0, 140.0);
    assert!(cut.starts_with("Relat") && cut.contains('…') && cut.ends_with(".docx"), "{cut}");
    assert!(width(&cut, font, 1.0) <= 140.0);
    assert_eq!(cut_middle("nota.txt", font, 1.0, 140.0), "nota.txt");
    // Too narrow for any of it, it is left to be cut at its end.
    assert_eq!(cut_middle(long, font, 1.0, 8.0), long);
}

/// Drawn again only where something changed, it is as when all of it is drawn.
#[test]
fn a_part_drawn_again_is_as_the_whole() {
    for style in LauncherStyle::ALL {
        let mut p = styled(style);
        if style == LauncherStyle::Spotlight {
            p.go(Page::Tab(LauncherTab::Apps));
            settle(&mut p);
        }
        dress(&mut p);
        let (w, h) = (p.card.width as usize, p.card.height as usize);
        let mut fonts = PanelFonts::new(1.0);
        let mut whole = vec![0u32; w * h];
        p.draw(&mut canvas_over(&mut whole, (w, h), &mut fonts), None);
        let mut regions = vec![p.field_rect(), p.page_rect().inflate(6.0)];
        regions.extend(p.plan.tabs.iter().map(|&(_, r)| p.tab_rect(r)));
        regions.extend(p.split_room());
        regions.extend(p.side_cards().iter().map(|&(_, r)| r));
        for r in regions {
            let clip = [r.x.floor(), r.y.floor(), r.right().ceil(), r.bottom().ceil()];
            let clip = [clip[0].max(0.0), clip[1].max(0.0), clip[2].min(w as f32), clip[3].min(h as f32)];
            let mut again = whole.clone();
            let rows = clip[1] as usize..clip[3] as usize;
            let cols = clip[0] as usize..clip[2] as usize;
            for y in rows.clone() {
                again[y * w..][cols.clone()].fill(0);
            }
            let mut canvas = canvas_over(&mut again, (w, h), &mut fonts);
            canvas.clip = Some(clip);
            p.draw(&mut canvas, None);
            let off = rows.flat_map(|y| cols.clone().map(move |x| y * w + x));
            let off = off.filter(|&at| again[at] != whole[at]).count();
            assert_eq!(off, 0, "{style:?} at {clip:?}");
        }
    }
}

/// Over a dark app and over a white page it has the tone of its theme, within the reach of its text, and
/// yet lets what is behind be seen.
#[test]
fn it_has_its_tone_over_anything() {
    let Ok(gpu) = HeadlessMenuGpu::new() else { return };
    for style in LauncherStyle::ALL {
        for theme in [DockTheme::light(), DockTheme::dark()] {
            let seen = [0xFF10_1114u32, 0xFFF6_F6F6].map(|color| {
                let mut p = styled(style);
                p.side.mode = theme.mode;
                if style == LauncherStyle::Spotlight {
                    p.go(Page::Tab(LauncherTab::Apps));
                    settle(&mut p);
                }
                let (size, out) = shoot_over(&gpu, &mut p, &theme, &|size| vec![color; (size.0 * size.1) as usize]);
                // Beside the page's end, where nothing is drawn.
                let x = p.pane().right() as u32 + 40 - 6;
                let at = ((40 + p.pane().h as u32 / 2) * size.0 + x) as usize;
                let [r, g, b] = [16, 8, 0].map(|shift| ((out[at] >> shift) & 255) as f32 / 255.0);
                0.2126 * r + 0.7152 * g + 0.0722 * b
            });
            let at = format!("{style:?} dark {}: {seen:?}", theme.mode.is_dark());
            if theme.mode.is_dark() {
                assert!(seen.iter().all(|&luma| luma < 0.42), "{at}");
            } else {
                assert!(seen.iter().all(|&luma| luma > 0.62), "{at}");
            }
            assert!(seen[1] - seen[0] > 0.15, "{at}");
        }
    }
}

/// Every style over a picture of one's own, a screen of 1366 by 768 such as one taken on a Mac, to lay
/// the two side by side: `MAKO_LAUNCHER_SNAPSHOT_OVER=<dir>` has it as `dark.ppm` and `light.ppm`.
#[test]
#[ignore = "writes PNG snapshots for manual review"]
fn launcher_over_a_picture() {
    let (Some(dir), Ok(from)) = (snapshot_dir(), std::env::var("MAKO_LAUNCHER_SNAPSHOT_OVER")) else { return };
    let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
    let display = ScreenRect::new(-9000, 0, 1366, 768);
    for (look, theme) in [("dark", DockTheme::dark()), ("light", DockTheme::light())] {
        let file = std::fs::read(format!("{from}/{look}.ppm")).expect("a picture");
        let picture = &file[file.len() - 1366 * 768 * 3..];
        let at = |x: usize, y: usize| {
            let [r, g, b] = [0, 1, 2].map(|part| u32::from(picture[(y * 1366 + x) * 3 + part]));
            0xFF00_0000 | (r << 16) | (g << 8) | b
        };
        for style in LauncherStyle::ALL {
            let mut opening = opening(display, 1.0, Language::PtBr);
            opening.preferences = LauncherPreferences { style, ..all_cards() };
            let mut p = panel_for(&opening, DockSide::Bottom);
            p.side.mode = theme.mode;
            p.side.play(side::playing(Some(photo(300, 300, 0))));
            for what in ["open", "tabs", "apps", "found"] {
                match what {
                    "tabs" => p.on_hover(Some((p.pane().cx() + 40.0, p.pane().y + 28.0))),
                    "apps" => _ = p.go(Page::Tab(LauncherTab::Apps)),
                    "found" => type_in(&mut p, "s"),
                    _ => {}
                }
                settle(&mut p);
                let [dx, dy, ..] = p.dock.now;
                let left = (p.card.x.min(dx as i32) - 40 - display.x).max(0) as usize;
                let top = (p.card.y.min(dy as i32) - 40).max(0) as usize;
                let (size, out) = shoot_over(&gpu, &mut p, &theme, &|(w, h)| {
                    let place = |i: usize| (left + i % w as usize, top + i / w as usize);
                    let own = (0..(w * h) as usize).map(place);
                    own.map(|(x, y)| at(x.min(1365), y.min(767))).collect()
                });
                let name = format!("over-{style:?}-{look}-{what}-{left}-{top}.png").to_lowercase();
                write_png(&dir.join(name), size, &out);
            }
        }
    }
}

/// Every style on each of its pages, light and dark:
/// `MAKO_LAUNCHER_SNAPSHOT_DIR=<dir> cargo test -p platform-windows launcher_styles_snapshot -- --ignored`
/// `MAKO_LAUNCHER_SNAPSHOT_ONLY` asks for those whose name has that in it.
#[test]
#[ignore = "writes PNG snapshots for manual review"]
fn launcher_styles_snapshot() {
    let Some(dir) = snapshot_dir() else { return };
    let only = std::env::var("MAKO_LAUNCHER_SNAPSHOT_ONLY").unwrap_or_default();
    let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
    for (look, theme) in [("dark", DockTheme::dark()), ("light", DockTheme::light())] {
        for style in LauncherStyle::ALL {
            for (kind, scale) in [(0, 1.0), (2, 1.0), (0, 2.0)] {
                let save = |p: &mut LauncherPanel, what: &str| {
                    let name = format!("style-{style:?}-{look}-{what}-{kind}-{scale}x.png").to_lowercase();
                    // The other backdrop and the other scale only for how each opens.
                    if !name.contains(&only) || (what != "open" && (kind, scale) != (0, 1.0)) {
                        return;
                    }
                    settle(p);
                    let (size, out) = shoot(&gpu, p, &theme, kind);
                    write_png(&dir.join(name), size, &out);
                };
                let display = ScreenRect::new(-9000, 0, (1920.0 * scale) as i32, (1080.0 * scale) as i32);
                let mut opening = opening(display, scale, Language::PtBr);
                opening.preferences = LauncherPreferences { style, ..all_cards() };
                let mut p = panel_for(&opening, DockSide::Bottom);
                p.side.mode = theme.mode;
                p.side.play(side::playing(Some(photo(300, 300, 0))));
                save(&mut p, "open");
                for tab in p.choice.tabs.clone() {
                    p.go(Page::Tab(tab));
                    save(&mut p, tab.label(shell_core::i18n::settings_strings(Language::EnUs)));
                }
                type_in(&mut p, "st");
                save(&mut p, "search");
                p.on_key(VK_ESCAPE.0);
                if p.plan.power.is_some() {
                    p.go(Page::Tab(p.choice.tabs[0]));
                    click(&mut p, Control::Power);
                    p.point_at(Some(POWER_CHOICES[1]));
                    p.aim_lens();
                    save(&mut p, "power");
                    p.set_split(false);
                    p.go(Page::Account);
                    save(&mut p, "account");
                    p.go(Page::Tab(p.choice.tabs[0]));
                    p.point_at(Some(Control::Tab(LauncherTab::Files)));
                    p.aim_lens();
                    save(&mut p, "pointed");
                }
                opening.preferences = LauncherPreferences { style, show_column: false, ..all_cards() };
                let mut p = panel_for(&opening, DockSide::Bottom);
                p.side.mode = theme.mode;
                if !style.floats() {
                    save(&mut p, "plain");
                }
            }
        }
    }
}

const ARROWS: [u16; 4] = [VK_LEFT.0, VK_RIGHT.0, VK_UP.0, VK_DOWN.0];

/// Where the arrow `vk` leads from `from`.
fn stepped(p: &mut LauncherPanel, from: Option<Control>, vk: u16) -> Option<Control> {
    p.point_at(from);
    p.by_keys = from.is_some();
    p.on_key(vk);
    settle(p);
    p.active
}

fn at_page(style: LauncherStyle, tab: LauncherTab, typed: &str) -> LauncherPanel {
    let mut p = styled(style);
    p.go(Page::Tab(tab));
    type_in(&mut p, typed);
    settle(&mut p);
    p
}

/// With nothing but the arrows one gets to everything, on every page of every style; and to everything
/// that is found, as a list and as icons.
#[test]
fn the_arrows_reach_everything_in_every_style() {
    for style in LauncherStyle::ALL {
        for (tab, typed) in LauncherTab::ALL.into_iter().flat_map(|tab| [(tab, ""), (tab, "s")]) {
            let mut p = at_page(style, tab, typed);
            let (mut seen, mut left) = (Vec::new(), vec![p.active]);
            while let Some(from) = left.pop() {
                for vk in ARROWS {
                    if let Some(to) = stepped(&mut p, from, vk).filter(|to| !seen.contains(to)) {
                        seen.push(to);
                        left.push(Some(to));
                    }
                }
            }
            let lost = p.controls().into_iter().map(|(control, _)| control).filter(|control| match control {
                // The levels beside it take left and right.
                Control::Part(Part::Mute) => false,
                Control::Result(_) => !seen.contains(control),
                _ => typed.is_empty() && !seen.contains(control),
            });
            let lost: Vec<Control> = lost.collect();
            assert!(lost.is_empty(), "{style:?} {tab:?} {typed:?}: {lost:?}");
        }
    }
}

/// Down and up go through all the rows of a page, those out of sight too, before they leave the page; and
/// neither goes from the page into the column beside it, or back.
#[test]
fn up_and_down_stay_where_they_are() {
    for style in LauncherStyle::ALL {
        let mut p = at_page(style, LauncherTab::Apps, "");
        let (grid, count) = p.cells().unwrap();
        assert!(p.scroll_end() > 0.0, "{style:?}: there is more than is seen");
        let mut down = vec![0];
        loop {
            let at = down[down.len() - 1];
            match stepped(&mut p, Some(Control::App(at)), VK_DOWN.0) {
                Some(Control::App(next)) if next != at => down.push(next),
                _ => break,
            }
            let now = p.rect_of(p.active.unwrap()).unwrap();
            assert!(p.view_rect().contains(now.cx(), now.cy()), "{style:?}: it is brought into sight");
        }
        assert!(down.len() > 4 && down.is_sorted(), "{style:?}: {down:?}");
        let (last, at) = (p.px(grid.cell(count - 1)), down[down.len() - 1]);
        assert!(p.px(grid.cell(at)).y > last.y - last.h * 1.5, "{style:?}: {down:?} of {count}");
        for &above in down[..down.len() - 1].iter().rev() {
            let from = p.active.filter(|from| matches!(from, Control::App(_))).or(Some(Control::App(at)));
            assert_eq!(stepped(&mut p, from, VK_UP.0), Some(Control::App(above)), "{style:?}: up again");
        }
        for tab in LauncherTab::ALL {
            let mut p = at_page(style, tab, "");
            for (from, _) in p.controls() {
                let area = p.area_of(from);
                for vk in [VK_UP.0, VK_DOWN.0] {
                    let to = stepped(&mut p, Some(from), vk).unwrap();
                    let to = p.area_of(to);
                    let crosses = matches!((area, to), (Area::Page, Area::Column) | (Area::Column, Area::Page));
                    assert!(!crosses, "{style:?} {tab:?}: {from:?} to {:?}", p.active);
                }
            }
        }
    }
}

/// Among icons that were found left and right go from one to the next; in a list they stay the text's.
#[test]
fn left_and_right_go_along_the_icons_found() {
    let mut p = at_page(LauncherStyle::Tahoe, LauncherTab::Apps, "s");
    let row = p.found_tiles().1.min(7);
    assert!(row > 2);
    for at in 1..row {
        p.on_key(VK_RIGHT.0);
        assert_eq!(p.active, Some(Control::Result(at)));
    }
    p.on_key(VK_RIGHT.0);
    assert_eq!(p.active, Some(Control::Result(row - 1)), "not down into the list");
    p.on_key(VK_LEFT.0);
    assert_eq!(p.active, Some(Control::Result(row - 2)));
    let opened = p.on_key(VK_RETURN.0);
    assert!(matches!(opened, PanelAction::Close(PanelOutcome::LaunchApp(_))), "it opens that one");
    let mut p = at_page(LauncherStyle::Classic, LauncherTab::Home, "st");
    p.on_key(VK_LEFT.0);
    assert_eq!(p.active, Some(Control::Result(0)));
    p.on_char('e');
    assert_eq!(p.query.text(), "set", "between the two");
    // Nor do up and down leave what was found.
    p.on_key(VK_UP.0);
    assert_eq!(p.active, Some(Control::Result(0)));
}

/// The keyboard is seen on the tab that is shown too.
#[test]
fn the_keyboard_is_seen_on_the_chosen_tab() {
    for style in [LauncherStyle::Classic, LauncherStyle::Bar, LauncherStyle::Sidebar] {
        let mut p = styled(style);
        let chosen = Some(Control::Tab(LauncherTab::Home));
        p.point_at(chosen);
        assert!(p.lens_target().is_none(), "{style:?}: the drop says it to the pointer");
        p.by_keys = true;
        assert!(p.lens_target().is_some(), "{style:?}");
    }
}
