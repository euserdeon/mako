use super::*;
use crate::grid::{Grid, GridMetrics};
use crate::items::testing::{disk, item};
use crate::scene::{IconNeed, Look, Previewed, Scene};
use shell_core::{Appearance, DesktopStackBy, IconBitmap};

const TODAY: Today = Today {
    unix_secs: 1_797_336_000,
    utc_offset_secs: 0,
};

fn displays() -> Vec<Display> {
    let display = |id: &str, main| Display {
        id: id.into(),
        width: 1920.0,
        height: 1080.0,
        area: RectF::new(0.0, 28.0, 1920.0, 970.0),
        scale: 1.0,
        main,
    };
    vec![display("a", true), display("b", false)]
}

/// Three files and a folder: `a.txt`, `b.txt`, `c.png`, `Work`, down the right column.
fn desktop() -> DesktopUi {
    let mut ui = DesktopUi::new(
        TextEngine::default(),
        DesktopPreferences::default(),
        Places::default(),
        TODAY,
    );
    ui.set_displays(displays());
    ui.set_files(vec![
        item("a.txt", false, 3),
        item("b.txt", false, 2),
        item("c.png", false, 1),
        item("Work", true, 1),
    ]);
    ui.set_active(true);
    ui
}

fn key(name: &str) -> NodeKey {
    NodeKey::Item(item(name, false, 0).key)
}

/// The middle of an item's icon.
fn icon(ui: &mut DesktopUi, name: &str) -> (f32, f32) {
    let node = ui.node(&key(name)).expect(name).clone();
    let rect = ui.parts(&node).icon;
    (rect.center_x(), rect.center_y())
}

fn label(ui: &mut DesktopUi, name: &str) -> (f32, f32) {
    let node = ui.node(&key(name)).expect(name).clone();
    let rect = ui.parts(&node).label;
    (rect.center_x(), rect.center_y())
}

fn click(ui: &mut DesktopUi, at: (f32, f32), mods: Mods) -> Vec<Effect> {
    let mut effects = ui.pointer_down(0, at, mods, 1);
    effects.extend(ui.pointer_up());
    effects
}

fn chosen(ui: &DesktopUi) -> Vec<String> {
    ui.chosen_items()
        .iter()
        .map(|item| item.label.clone())
        .collect()
}

const PLAIN: Mods = Mods {
    ctrl: false,
    shift: false,
    alt: false,
};
const CTRL: Mods = Mods {
    ctrl: true,
    shift: false,
    alt: false,
};
const SHIFT: Mods = Mods {
    ctrl: false,
    shift: true,
    alt: false,
};
const NOWHERE: (f32, f32) = (300.0, 500.0);

#[test]
fn clicks_choose_one_add_one_or_none() {
    let mut ui = desktop();
    let (a, b) = (icon(&mut ui, "a.txt"), icon(&mut ui, "b.txt"));
    click(&mut ui, a, PLAIN);
    assert_eq!(chosen(&ui), ["a.txt"]);
    click(&mut ui, b, CTRL);
    assert_eq!(chosen(&ui), ["a.txt", "b.txt"]);
    click(&mut ui, a, CTRL);
    assert_eq!(chosen(&ui), ["b.txt"]);
    click(&mut ui, a, CTRL);
    // A plain click on one of several leaves that one, once it is let go without a drag.
    ui.pointer_down(0, b, PLAIN, 1);
    assert_eq!(chosen(&ui).len(), 2, "they can still be dragged together");
    ui.pointer_up();
    assert_eq!(chosen(&ui), ["b.txt"]);
    click(&mut ui, NOWHERE, PLAIN);
    assert!(chosen(&ui).is_empty());
}

#[test]
fn shift_takes_all_between_in_an_order_and_one_more_in_free_places() {
    let mut ui = desktop();
    let (work, b) = (icon(&mut ui, "Work"), icon(&mut ui, "b.txt"));
    click(&mut ui, work, PLAIN);
    click(&mut ui, b, SHIFT);
    assert_eq!(chosen(&ui).len(), 2);

    ui.set_prefs(DesktopPreferences {
        sort_by: DesktopSort::Name,
        ..DesktopPreferences::default()
    });
    let (a, work) = (icon(&mut ui, "a.txt"), icon(&mut ui, "Work"));
    click(&mut ui, a, PLAIN);
    click(&mut ui, work, SHIFT);
    assert_eq!(chosen(&ui), ["a.txt", "b.txt", "c.png", "Work"]);
}

#[test]
fn a_double_click_opens_and_a_slow_second_one_renames() {
    let mut ui = desktop();
    let name = label(&mut ui, "a.txt");
    assert!(!click(&mut ui, name, PLAIN).contains(&Effect::RenameSoon));
    let opened = ui.pointer_down(0, name, PLAIN, 2);
    let path = item("a.txt", false, 0).path().clone();
    assert!(opened.contains(&Effect::Open(vec![path.clone()])));
    ui.pointer_up();

    assert!(click(&mut ui, name, PLAIN).contains(&Effect::RenameSoon));
    ui.rename_due();
    let state = &ui.renaming.as_ref().expect("editing").state;
    assert_eq!(state.field.text(), "a.txt");
    assert_eq!(state.field.selection(), Some((0, 1)), "not the extension");
    ui.letter('z', 0);
    ui.letter(':', 0);
    assert_eq!(
        ui.key(Key::Enter, PLAIN),
        [Effect::Rename {
            from: path,
            to: "z.txt".into()
        }],
        "a name cannot hold a colon"
    );
}

#[test]
fn a_click_on_the_icon_of_a_chosen_item_does_not_rename_it() {
    let mut ui = desktop();
    let at = icon(&mut ui, "a.txt");
    click(&mut ui, at, PLAIN);
    assert!(!click(&mut ui, at, PLAIN).contains(&Effect::RenameSoon));
}

#[test]
fn escape_and_an_empty_name_change_nothing() {
    let mut ui = desktop();
    let at = icon(&mut ui, "a.txt");
    click(&mut ui, at, PLAIN);
    ui.key(Key::F2, PLAIN);
    ui.letter('q', 0);
    assert!(ui.key(Key::Escape, PLAIN).is_empty());
    assert!(ui.renaming.is_none());
    ui.key(Key::F2, PLAIN);
    ui.key(Key::Letter('a'), CTRL);
    ui.key(Key::Backspace, PLAIN);
    assert!(ui.key(Key::Enter, PLAIN).is_empty());
}

#[test]
fn what_a_name_hides_is_put_back() {
    let mut ui = desktop();
    let mut link = item("Chrome.lnk", false, 1);
    link.label = "Chrome".into();
    ui.set_files(vec![link]);
    let at = icon(&mut ui, "Chrome.lnk");
    click(&mut ui, at, PLAIN);
    ui.key(Key::F2, PLAIN);
    ui.key(Key::End, PLAIN);
    ui.letter('!', 0);
    let Some(Effect::Rename { to, .. }) = ui.key(Key::Enter, PLAIN).pop() else {
        panic!("renamed");
    };
    assert_eq!(to, "Chrome!.lnk");
}

#[test]
fn a_renamed_item_stays_in_its_place_and_chosen() {
    let mut ui = desktop();
    let at = ui.node(&key("b.txt")).unwrap().at;
    let on = icon(&mut ui, "b.txt");
    click(&mut ui, on, PLAIN);
    let (from, to) = (item("b.txt", false, 2), item("new name.txt", false, 2));
    ui.renamed(&from.key, &to.key);
    ui.set_files(vec![
        item("a.txt", false, 3),
        to,
        item("c.png", false, 1),
        item("Work", true, 1),
    ]);
    assert_eq!(ui.node(&key("new name.txt")).unwrap().at, at);
    assert_eq!(chosen(&ui), ["new name.txt"]);
}

#[test]
fn the_rubber_band_chooses_what_it_touches_and_lets_go_of_it_again() {
    let mut ui = desktop();
    let (a, b) = (icon(&mut ui, "a.txt"), icon(&mut ui, "b.txt"));
    let from = (a.0 - 200.0, a.1 - 20.0);
    ui.pointer_down(0, from, PLAIN, 1);
    ui.pointer_move(0, (from.0 + 2.0, from.1));
    assert!(ui.band.is_none(), "a click is no band");
    ui.pointer_move(0, (b.0, b.1));
    assert_eq!(chosen(&ui), ["a.txt", "b.txt"]);
    ui.pointer_move(0, (a.0, a.1));
    assert_eq!(chosen(&ui), ["a.txt"]);
    ui.pointer_up();
    assert!(ui.band.is_none());
    // With Ctrl, what was chosen is taken out.
    ui.pointer_down(0, from, CTRL, 1);
    ui.pointer_move(0, (b.0, b.1));
    assert_eq!(chosen(&ui), ["b.txt"]);
    ui.pointer_cancel();
    assert!(ui.band.is_none());
}

#[test]
fn a_drag_moves_the_chosen_items_together() {
    let mut ui = desktop();
    let (a, b) = (icon(&mut ui, "a.txt"), icon(&mut ui, "b.txt"));
    click(&mut ui, a, PLAIN);
    click(&mut ui, b, CTRL);
    ui.pointer_down(0, a, PLAIN, 1);
    assert!(ui.pointer_move(0, (a.0 - 2.0, a.1)).is_empty());
    let Some(Effect::Drag { paths }) = ui.pointer_move(0, (a.0 - 30.0, a.1)).pop() else {
        panic!("a drag starts");
    };
    assert_eq!(paths.len(), 2);
    let before: Vec<(f32, f32)> = ["a.txt", "b.txt"]
        .iter()
        .map(|name| ui.node(&key(name)).unwrap().at)
        .collect();
    let (plan, effects) = ui.dropped(0, (a.0 - 600.0, a.1 + 50.0), true);
    assert_eq!(plan, DropPlan::Placed);
    assert_eq!(effects, [Effect::SavePlaces]);
    for (name, at) in ["a.txt", "b.txt"].iter().zip(before) {
        let now = ui.node(&key(name)).unwrap().at;
        assert_eq!((now.0.round(), now.1.round()), ((at.0 - 600.0).round(), (at.1 + 50.0).round()));
    }
    ui.drag_ended();
    assert_eq!(ui.node(&key("c.png")).unwrap().display, 0);
}

#[test]
fn an_item_goes_to_the_other_display_and_stays() {
    let mut ui = desktop();
    let a = icon(&mut ui, "a.txt");
    ui.pointer_down(0, a, PLAIN, 1);
    ui.pointer_move(0, (a.0 - 30.0, a.1));
    ui.dropped(1, (500.0, 400.0), true);
    assert_eq!(ui.node(&key("a.txt")).unwrap().display, 1);
    ui.set_files(ui.files.clone());
    assert_eq!(ui.node(&key("a.txt")).unwrap().display, 1);
}

#[test]
fn files_go_into_a_folder_but_never_into_itself() {
    let mut ui = desktop();
    let (a, work) = (icon(&mut ui, "a.txt"), icon(&mut ui, "Work"));
    let folder = item("Work", true, 0).path().clone();
    ui.pointer_down(0, a, PLAIN, 1);
    ui.pointer_move(0, (a.0 - 30.0, a.1));
    assert_eq!(ui.drag_over(0, work, true), DropPlan::Onto(folder.clone()));
    assert_eq!(ui.drop_on, Some(key("Work")));
    ui.drag_left();
    assert_eq!(ui.drop_on, None);
    ui.drag_ended();

    ui.pointer_down(0, work, PLAIN, 1);
    ui.pointer_up();
    ui.pointer_down(0, work, PLAIN, 1);
    ui.pointer_move(0, (work.0 - 9.0, work.1));
    assert_eq!(ui.drag_over(0, work, true), DropPlan::Placed);
    ui.drag_ended();

    // From another window: onto the desktop, or into the folder; never into a text file.
    assert_eq!(ui.drag_over(0, NOWHERE, false), DropPlan::Desktop);
    assert_eq!(ui.drag_over(0, work, false), DropPlan::Onto(folder));
    assert_eq!(ui.drag_over(0, a, false), DropPlan::Desktop);
}

#[test]
fn in_an_order_a_drop_puts_nothing_out_of_it() {
    let mut ui = desktop();
    ui.set_prefs(DesktopPreferences {
        sort_by: DesktopSort::Name,
        ..DesktopPreferences::default()
    });
    let a = icon(&mut ui, "a.txt");
    let before = ui.nodes.clone();
    ui.pointer_down(0, a, PLAIN, 1);
    ui.pointer_move(0, (a.0 - 30.0, a.1));
    assert_eq!(ui.dropped(0, NOWHERE, true).0, DropPlan::Refuse);
    assert_eq!(ui.nodes, before);
}

#[test]
fn a_file_dropped_from_elsewhere_lies_where_it_was_let_go() {
    let mut ui = desktop();
    ui.await_drop(&["photo.jpg".into()], 0, (700.0, 400.0));
    let mut files = ui.files.clone();
    files.push(item("photo (1).jpg", false, 9));
    files.push(item("other.zip", false, 9));
    assert_eq!(ui.set_files(files), [Effect::SavePlaces]);
    let at = icon(&mut ui, "photo (1).jpg");
    assert!((at.0 - 700.0).abs() < 2.0 && (at.1 - 400.0).abs() < 30.0, "{at:?}");
    assert!(icon(&mut ui, "other.zip").0 > 1700.0, "the rest fill the grid");
}

#[test]
fn a_new_folder_is_chosen_and_named_at_once() {
    let mut ui = desktop();
    let new = item("untitled folder", true, 9);
    ui.expect(new.key.clone(), true);
    assert!(ui.renaming.is_none());
    let mut files = ui.files.clone();
    files.push(new);
    ui.set_files(files);
    assert_eq!(chosen(&ui), ["untitled folder"]);
    assert!(ui.renaming.is_some());
}

#[test]
fn the_arrows_go_to_the_nearest_item_and_letters_find_one() {
    let mut ui = desktop();
    // a.txt, b.txt, c.png and Work lie down one column.
    ui.key(Key::Down, PLAIN);
    assert_eq!(chosen(&ui), ["a.txt"], "the first one when none is chosen");
    ui.key(Key::Down, PLAIN);
    assert_eq!(chosen(&ui), ["b.txt"]);
    ui.key(Key::Down, SHIFT);
    assert_eq!(chosen(&ui), ["b.txt", "c.png"]);
    ui.key(Key::Left, PLAIN);
    assert_eq!(chosen(&ui).len(), 2, "there is nothing there");
    ui.key(Key::Tab, PLAIN);
    assert_eq!(chosen(&ui), ["Work"]);
    ui.letter('c', 10);
    assert_eq!(chosen(&ui), ["c.png"]);
    ui.letter('w', 5_000);
    assert_eq!(chosen(&ui), ["Work"]);
    ui.key(Key::Escape, PLAIN);
    assert!(chosen(&ui).is_empty());
}

#[test]
fn the_keys_do_what_the_finders_do() {
    let mut ui = desktop();
    let at = icon(&mut ui, "a.txt");
    click(&mut ui, at, PLAIN);
    let path = vec![item("a.txt", false, 0).path().clone()];
    let expected = [
        (Key::Enter, PLAIN, Effect::Open(path.clone())),
        (Key::Down, CTRL, Effect::Open(path.clone())),
        (Key::Delete, PLAIN, Effect::Trash(path.clone())),
        (Key::Backspace, CTRL, Effect::Trash(path.clone())),
        (Key::Delete, SHIFT, Effect::DeleteForGood(path.clone())),
        (Key::Letter('d'), CTRL, Effect::Duplicate(path.clone())),
        (Key::Letter('i'), CTRL, Effect::GetInfo(path.clone())),
        (Key::Letter('j'), CTRL, Effect::ViewOptions),
        (Key::Letter('z'), CTRL, Effect::Undo),
        (
            Key::Letter('x'),
            CTRL,
            Effect::Copy {
                paths: path,
                cut: true,
            },
        ),
    ];
    for (key, mods, effect) in expected {
        assert_eq!(ui.key(key, mods), [effect], "{key:?}");
    }
    assert!(ui.key(Key::Letter('d'), PLAIN).is_empty());
    let Some(Effect::QuickLook(paths)) = ui.key(Key::Space, PLAIN).pop() else {
        panic!("Quick Look");
    };
    assert_eq!(paths[0], item("a.txt", false, 0).path().clone());
    assert_eq!(paths.len(), 4, "the arrows go on through the desktop");
    ui.key(Key::Escape, PLAIN);
    assert!(ui.key(Key::Delete, PLAIN).is_empty(), "nothing is chosen");
}

#[test]
fn a_right_click_chooses_what_is_under_it_first() {
    let mut ui = desktop();
    let (a, b) = (icon(&mut ui, "a.txt"), icon(&mut ui, "b.txt"));
    click(&mut ui, a, PLAIN);
    let kind = |effects: Vec<Effect>| {
        effects
            .into_iter()
            .find_map(|effect| match effect {
                Effect::Menu { kind, .. } => Some(kind),
                _ => None,
            })
            .expect("a menu")
    };
    assert!(matches!(kind(ui.menu_at(0, b)), MenuKind::File { name, .. } if name == "b.txt"));
    assert_eq!(chosen(&ui), ["b.txt"]);
    click(&mut ui, a, CTRL);
    let several = kind(ui.menu_at(0, b));
    assert!(matches!(several, MenuKind::Several { files: 2, .. }));
    assert_eq!(kind(ui.menu_at(0, NOWHERE)), MenuKind::Desktop);
    assert!(chosen(&ui).is_empty());
}

#[test]
fn a_stack_opens_with_a_click_and_stands_for_its_files() {
    let mut ui = desktop();
    ui.act(&MenuAction::UseStacks);
    assert_eq!(ui.nodes.len(), 3, "Work, c.png and the two texts");
    let stack = ui
        .nodes
        .iter()
        .find(|node| matches!(node.key, NodeKey::Stack(_)))
        .expect("a stack")
        .clone();
    let rect = ui.parts(&stack).icon;
    let at = (rect.center_x(), rect.center_y());
    ui.pointer_down(0, at, PLAIN, 1);
    assert_eq!(chosen(&ui).len(), 2, "both of its files");
    ui.pointer_up();
    assert_eq!(ui.nodes.len(), 5);
    click(&mut ui, at, PLAIN);
    assert_eq!(ui.nodes.len(), 3);
    let Some(Effect::SetPrefs(prefs)) = ui.act(&MenuAction::StackBy(DesktopStackBy::Tags)).pop()
    else {
        panic!("the choice is kept");
    };
    assert!(prefs.use_stacks && prefs.stack_by == DesktopStackBy::Tags);
}

#[test]
fn from_an_order_to_free_places_nothing_jumps() {
    let mut ui = desktop();
    ui.act(&MenuAction::SortBy(DesktopSort::Modified));
    let before: Vec<_> = ui.nodes.iter().map(|node| (node.key.clone(), node.at)).collect();
    ui.act(&MenuAction::SortBy(DesktopSort::None));
    for (key, at) in before {
        let now = ui.node(&key).unwrap().at;
        assert!((now.0 - at.0).abs() < 0.1 && (now.1 - at.1).abs() < 0.1);
    }
}

#[test]
fn a_disk_only_moves_about_the_desktop() {
    let mut ui = desktop();
    let usb = disk("E", DiskKind::External);
    ui.set_disks(vec![(usb.entry.clone(), DiskKind::External)]);
    let node = ui.node(&NodeKey::Item(usb.key)).expect("shown").clone();
    let rect = ui.parts(&node).icon;
    let at = (rect.center_x(), rect.center_y());
    let work = icon(&mut ui, "Work");
    ui.pointer_down(0, at, PLAIN, 1);
    assert_eq!(
        ui.pointer_move(0, (at.0 - 40.0, at.1)).pop(),
        Some(Effect::Drag { paths: Vec::new() })
    );
    assert_eq!(ui.drag_over(0, work, true), DropPlan::Placed);
    ui.drag_ended();
    assert!(ui.act(&MenuAction::Trash).is_empty());
}

#[test]
fn a_click_on_the_wallpaper_shows_the_desktop_only_when_asked_to() {
    let mut ui = desktop();
    assert!(!click(&mut ui, NOWHERE, PLAIN).contains(&Effect::RevealDesktop));
    ui.set_prefs(DesktopPreferences {
        click_reveals: true,
        ..DesktopPreferences::default()
    });
    assert!(click(&mut ui, NOWHERE, PLAIN).contains(&Effect::RevealDesktop));
}

#[test]
fn losing_the_keyboard_keeps_the_name_typed_so_far() {
    let mut ui = desktop();
    let at = icon(&mut ui, "a.txt");
    click(&mut ui, at, PLAIN);
    ui.key(Key::F2, PLAIN);
    ui.letter('n', 0);
    assert!(matches!(&ui.set_active(false)[..], [Effect::Rename { to, .. }] if to == "n.txt"));
}

#[test]
fn the_first_icon_is_where_the_finder_puts_it() {
    let mut ui = desktop();
    let metrics = GridMetrics::new(&DesktopPreferences::default());
    assert_eq!((metrics.cell_w, metrics.cell_h), (124.0, 112.0));
    let first = icon(&mut ui, "a.txt");
    assert!((1920.0 - first.0 - 67.0).abs() < 0.6, "{first:?}");
    let grid = Grid::new(metrics, displays()[0].area);
    assert_eq!((grid.columns, grid.rows), (15, 8));
    let node = ui.nodes[0].clone();
    let parts = ui.parts(&node);
    // The box starts 8 to 9 points under the menu bar, and the name's first line is centred
    // 14.5 points under the icon.
    assert!((parts.icon.y - 28.0 - 8.5).abs() < 2.0, "{:?}", parts.icon);
    let line = parts.label.y + (metrics.line + 1.5) * 0.5;
    assert!((line - parts.icon.bottom() - 14.5).abs() < 0.6);
}

/// A game's shortcut is a site with an icon of its own, and Mako's would hide it.
#[test]
fn the_system_is_asked_only_for_icons_that_mako_does_not_have() {
    let mut ui = desktop();
    let names = ["a.torrent", "b.msi", "c.json", "game.url", "app.lnk", "x.unknown"];
    ui.set_files(names.iter().map(|name| item(name, false, 1)).collect());
    let mut asked: Vec<String> = Scene::new()
        .wants(&ui)
        .into_iter()
        .map(|want| match want.need {
            crate::scene::IconNeed::Own { path } => path.file_name().unwrap().to_string_lossy().into_owned(),
            other => format!("{other:?}"),
        })
        .collect();
    asked.sort();
    assert_eq!(asked, [r#"Kind { extension: "unknown" }"#, "app.lnk", "game.url"]);
}

/// Nothing is drawn while nothing changes, and a change draws only where it is.
#[test]
fn only_what_changes_is_drawn() {
    let mut ui = desktop();
    let look = Look::new(&Appearance::default(), false);
    let mut scene = Scene::new();
    let size = |damage: &[mako_ui::ClipRect]| -> i32 {
        damage
            .iter()
            .map(|part| (part.x1 - part.x0) * (part.y1 - part.y0))
            .sum()
    };
    assert_eq!(size(&scene.draw(&mut ui, 0, &look).2), 1920 * 1080);
    assert!(scene.draw(&mut ui, 0, &look).2.is_empty(), "at rest");
    let at = icon(&mut ui, "a.txt");
    click(&mut ui, at, PLAIN);
    let share = size(&scene.draw(&mut ui, 0, &look).2);
    assert!(share > 0 && share < 1920 * 1080 / 40, "{share}");
    assert!(ui.take_dirty(0));
    assert!(!ui.take_dirty(0), "nothing asks for another frame");
    // Part by part, the picture is the one drawn whole.
    let partly = scene.draw(&mut ui, 0, &look).0.to_vec();
    let whole = Scene::new().draw(&mut ui, 0, &look).0.to_vec();
    assert!(partly == whole);
}

#[test]
fn each_icon_is_asked_for_once_and_dropped_with_its_file() {
    let mut ui = desktop();
    ui.set_files(vec![
        item("app.exe", false, 1),
        item("pic.png", false, 1),
        item("x.unknown", false, 1),
        item("notes.txt", false, 1),
    ]);
    let mut scene = Scene::new();
    assert_eq!(scene.wants(&ui).len(), 3, "a text has Mako's own icon");
    assert!(scene.wants(&ui).is_empty());
    ui.set_prefs(DesktopPreferences {
        icon_size: 120.0,
        ..DesktopPreferences::default()
    });
    assert_eq!(scene.wants(&ui).len(), 2, "larger, but for the preview");
    ui.set_files(vec![item("pic.png", false, 2)]);
    assert_eq!(scene.wants(&ui).len(), 1, "saved again, it shows what it is now");
}

#[test]
fn a_film_plays_where_the_pointer_rests_and_draws_only_itself() {
    let picture = |colour: u32| IconBitmap::new(128, 128, vec![colour; 128 * 128]);
    let mut ui = desktop();
    ui.set_files(vec![item("film.mp4", false, 1), item("pic.png", false, 1), item("notes.txt", false, 1)]);
    let look = Look::new(&Appearance::default(), false);
    let mut scene = Scene::new();
    let wants = scene.wants(&ui);
    assert_eq!(wants.len(), 2);
    let film = wants.last().expect("the film").clone();
    assert!(matches!(film.need, IconNeed::Preview { of: Previewed::Film, .. }), "the last one asked for");

    let at = icon(&mut ui, "film.mp4");
    let under = |ui: &mut DesktopUi, at| ui.at_rest_under(0, at).map(|item| item.label.clone());
    let item = ui.at_rest_under(0, at).expect("the film").clone();
    assert_eq!(scene.film_of(&item, true), None, "one with no picture cannot be read");
    scene.put_icon(film.key.clone(), picture(0xFF_202020));
    let (key, path) = scene.film_of(&item, true).expect("it can play");
    assert_eq!((&key, &path), (&film.key, &item.entry.path));
    assert_eq!(scene.film_of(&item, false), None, "with no previews it is the icon of its kind");

    ui.draw_all();
    scene.draw(&mut ui, 0, &look);
    for colour in [0xFF_FF0000, 0xFF_00FF00] {
        assert!(scene.show_frame(Some((key.clone(), picture(colour)))));
        let (pixels, (width, height), parts) = scene.draw(&mut ui, 0, &look);
        assert_eq!(pixels[at.1 as usize * width + at.0 as usize], colour);
        let drawn: i32 = parts.iter().map(|part| (part.x1 - part.x0) * (part.y1 - part.y0)).sum();
        assert!(drawn > 0 && drawn < (width * height) as i32 / 40, "{drawn}");
    }
    assert!(scene.show_frame(None));
    let (pixels, (width, _), _) = scene.draw(&mut ui, 0, &look);
    assert_eq!(pixels[at.1 as usize * width + at.0 as usize], 0xFF_202020, "the still one again");
    assert!(!scene.show_frame(None), "nothing more to draw");

    assert_eq!(under(&mut ui, (300.0, 500.0)), None);
    ui.hold(true);
    assert_eq!(under(&mut ui, at), None, "under a menu or a drag");
    ui.hold(false);
    assert_eq!(under(&mut ui, at).as_deref(), Some("film.mp4"));
    ui.set_reduced_motion(true);
    assert_eq!(under(&mut ui, at), None);
}

#[test]
fn a_name_is_edited_with_the_pointer_and_the_clipboard_too() {
    let mut ui = desktop();
    let at = icon(&mut ui, "a.txt");
    click(&mut ui, at, PLAIN);
    ui.key(Key::F2, PLAIN);
    let (display, field) = ui.rename_field().unwrap();
    let end = (field.right() - 3.0, field.center_y());
    ui.pointer_down(display, end, PLAIN, 1);
    let state = &ui.renaming.as_ref().expect("still editing").state;
    assert_eq!((state.field.cursor(), state.field.selection()), (5, None));
    ui.pointer_down(display, end, PLAIN, 2);
    assert_eq!(
        ui.key(Key::Letter('x'), CTRL),
        [Effect::CopyText("a.txt".into())]
    );
    assert_eq!(ui.key(Key::Letter('v'), CTRL), [Effect::PasteText]);
    ui.paste_text("plan: b/c\r\nsecond line");
    // A click elsewhere ends it, and keeps the name.
    let effects = ui.pointer_down(0, NOWHERE, PLAIN, 1);
    assert!(
        effects.contains(&Effect::Rename {
            from: item("a.txt", false, 0).path().clone(),
            to: "plan bc".into()
        }),
        "{effects:?}"
    );
}

/// A copy that ends while a menu is open on another file must not put itself in its place.
#[test]
fn a_file_that_arrives_under_a_menu_is_not_what_the_menu_acts_on() {
    let mut ui = desktop();
    let at = icon(&mut ui, "a.txt");
    ui.menu_at(0, at);
    let meant = ui.chosen.clone();
    ui.hold(true);
    let mut files = ui.files.clone();
    files.push(item("a copy.txt", false, 9));
    ui.expect(item("a copy.txt", false, 9).key, false);
    ui.set_files(files.clone());
    assert!(ui.still_chosen(&meant));
    assert_eq!(chosen(&ui), ["a.txt"]);
    ui.hold(false);
    assert_eq!(chosen(&ui), ["a copy.txt"], "chosen once the menu is closed");

    ui.menu_at(0, at);
    let meant = ui.chosen.clone();
    files.retain(|file| file.label != "a.txt");
    ui.set_files(files);
    assert!(!ui.still_chosen(&meant), "it is gone: the menu does nothing");
}

#[test]
fn a_long_line_under_a_name_is_inside_what_is_drawn_again() {
    let mut ui = desktop();
    ui.set_prefs(DesktopPreferences {
        item_info: true,
        icon_size: 16.0,
        grid_spacing: 0.0,
        ..DesktopPreferences::default()
    });
    let key = item("Work", true, 1).key;
    ui.set_info(&key, "931,5 GB, 500,25 GB livres".into());
    let node = ui.node(&NodeKey::Item(key)).unwrap().clone();
    let parts = ui.parts(&node);
    let size = ui.prefs.text_size - 1.0;
    let wide = ui.labels.width("931,5 GB, 500,25 GB livres", size, 1.0);
    assert!(parts.all.width >= wide + 8.0);
}

/// Twenty-two files in cells of their own, as by hand: the order of their names says nothing.
fn snapped() -> DesktopUi {
    let mut ui = DesktopUi::new(
        TextEngine::default(),
        DesktopPreferences {
            sort_by: DesktopSort::SnapToGrid,
            icon_size: 48.0,
            ..DesktopPreferences::default()
        },
        Places::default(),
        TODAY,
    );
    ui.set_displays(displays());
    ui.set_files((0..22).map(|n| item(&format!("{:02}.txt", n * 7 % 22), false, 1)).collect());
    ui
}

fn resized(ui: &mut DesktopUi, icon_size: f32) -> Vec<Effect> {
    ui.set_prefs(DesktopPreferences {
        icon_size,
        ..ui.prefs
    })
}

/// The column, from the right, and the row of each item.
fn cells(ui: &DesktopUi) -> BTreeMap<NodeKey, (i32, i32)> {
    let metrics = ui.metrics();
    ui.nodes
        .iter()
        .map(|node| {
            let column = (1915.0 - node.at.0) / metrics.cell_w - 1.0;
            let row = (node.at.1 - 29.0) / metrics.cell_h;
            (node.key.clone(), (column.round() as i32, row.round() as i32))
        })
        .collect()
}

#[test]
fn another_icon_size_leaves_each_item_in_its_cell() {
    let mut ui = snapped();
    // One far from the others.
    let (display, to) = (0, (400.0, 500.0));
    let from = icon(&mut ui, "03.txt");
    ui.pointer_down(display, from, PLAIN, 1);
    ui.pointer_move(display, to);
    ui.dropped(display, to, true);
    let before = cells(&ui);
    for size in [52.0, 56.0, 60.0, 56.0, 44.0, 32.0] {
        resized(&mut ui, size);
        let rows = Grid::new(ui.metrics(), ui.displays[0].area).rows as i32;
        let now = cells(&ui);
        for (key, cell) in before.iter().filter(|(_, cell)| cell.1 < rows) {
            assert_eq!(now[key], *cell, "{key:?} at {size}");
        }
        // The others have a cell of their own all the same.
        assert_eq!(now.values().collect::<BTreeSet<_>>().len(), 22, "at {size}");
    }
    // Larger than the display has rows for: each has a cell of its own, and goes back later.
    resized(&mut ui, 128.0);
    let most: BTreeSet<_> = cells(&ui).into_values().collect();
    assert_eq!(most.len(), 22);
    resized(&mut ui, 48.0);
    assert_eq!(cells(&ui), before);
}

#[test]
fn what_is_dropped_on_a_cell_in_use_goes_next_to_it() {
    let mut ui = snapped();
    let before = cells(&ui);
    let (from, to) = (icon(&mut ui, "01.txt"), icon(&mut ui, "05.txt"));
    ui.pointer_down(0, from, PLAIN, 1);
    ui.pointer_move(0, (to.0, to.1 + 40.0));
    // Below the icon, so that it is put down and not opened with it.
    ui.dropped(0, (to.0 - 45.0, to.1), true);
    let now = cells(&ui);
    assert_eq!(now[&key("05.txt")], before[&key("05.txt")]);
    assert_ne!(now[&key("01.txt")], before[&key("05.txt")]);
}

#[test]
fn an_item_freed_from_the_grid_stays_where_it_lies() {
    let mut ui = snapped();
    resized(&mut ui, 80.0);
    let before: Vec<_> = ui.nodes.iter().map(|node| (node.key.clone(), node.at)).collect();
    let saved = Places::from_json(&ui.places.to_json());
    assert_eq!(saved, ui.places);
    ui.set_prefs(DesktopPreferences {
        sort_by: DesktopSort::None,
        ..ui.prefs
    });
    for (node, (key, at)) in ui.nodes.iter().zip(&before) {
        assert_eq!(node.key, *key);
        assert!((node.at.0 - at.0).abs() < 0.01 && (node.at.1 - at.1).abs() < 0.01, "{key:?}");
    }
}

#[test]
fn a_new_size_is_glided_to_and_then_all_is_still() {
    let mut ui = snapped();
    assert!(!ui.is_moving(), "a desktop that appears lies where it is");
    let place = |ui: &mut DesktopUi| {
        let node = ui.node(&key("16.txt")).unwrap().clone();
        (ui.parts_shown(&node), ui.parts(&node))
    };
    let (start, _) = place(&mut ui);
    resized(&mut ui, 96.0);
    ui.take_dirty(0);
    let (shown, target) = place(&mut ui);
    assert!(shown.moving);
    assert!((shown.icon.x - start.icon.x).abs() < 0.6, "it sets out from where it lay");
    assert!((target.icon.x - start.icon.x).abs() > 20.0);
    let mut before = shown;
    let mut frames = 0;
    while ui.is_moving() {
        ui.tick(1.0 / 120.0);
        assert!(ui.take_dirty(0), "each frame is drawn");
        let (now, _) = place(&mut ui);
        assert!(now.icon.width >= before.icon.width - 0.01, "it only grows");
        before = now;
        frames += 1;
        assert!(frames < 240, "it comes to rest");
    }
    assert!(frames > 20, "{frames}");
    assert_eq!(before, place(&mut ui).1);
    ui.tick(1.0 / 120.0);
    assert!(!ui.take_dirty(0), "nothing is drawn at rest");
}

#[test]
fn what_is_let_go_glides_from_there_to_its_cell() {
    let mut ui = snapped();
    let from = icon(&mut ui, "03.txt");
    ui.pointer_down(0, from, PLAIN, 1);
    ui.pointer_move(0, (430.0, 520.0));
    ui.dropped(0, (430.0, 520.0), true);
    let node = ui.node(&key("03.txt")).unwrap().clone();
    let shown = ui.parts_shown(&node).icon;
    assert!((shown.center_x() - 430.0).abs() < 1.0 && (shown.center_y() - 520.0).abs() < 1.0);
    // Nothing else moves for it.
    let other = ui.node(&key("04.txt")).unwrap().clone();
    assert!(!ui.parts_shown(&other).moving);
}
