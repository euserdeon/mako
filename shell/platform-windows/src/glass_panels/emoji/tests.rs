use std::cell::RefCell;
use std::path::PathBuf;

use super::super::place::Side;
use super::super::pour::{ARROW_PAD, PAD, SMALLEST};
use super::super::tests::{FRAME, desktop_backdrop, draw_panel_offscreen, render_panel_glass};
use super::*;

const NOBODY: &dyn Fn(String) = &|_| {};

fn panel_in<'a>(
    lang: Language,
    recent: &[&str],
    left: Option<Left>,
    insert: &'a dyn Fn(String),
) -> EmojiPanel<'a> {
    let recent = recent.iter().map(ToString::to_string).collect();
    let habits = EmojiHabits {
        recent,
        ..EmojiHabits::default()
    };
    let arrow = Arrow {
        side: Side::Top,
        at: 160.0,
    };
    EmojiPanel::new(
        (lang, 1.0, false),
        Some(((0, 0), arrow)),
        habits,
        Face::Windows,
        left,
        insert,
    )
}

fn panel(recent: &[&str]) -> EmojiPanel<'static> {
    panel_in(Language::EnUs, recent, None, NOBODY)
}

fn typed(panel: &mut EmojiPanel<'_>, text: &str) {
    for ch in text.chars() {
        assert!(panel.on_char(ch), "{ch:?} of {text:?}");
    }
}

/// What closing with `action` types.
fn inserted(panel: &mut EmojiPanel<'_>, action: PanelAction) -> String {
    assert!(
        matches!(action, PanelAction::Close(PanelOutcome::Closed)),
        "it did not close"
    );
    panel.picked.take().expect("nothing was picked")
}

fn click(panel: &mut EmojiPanel<'_>, (x, y): (f32, f32)) -> PanelAction {
    panel.on_click(x, y);
    panel.on_release(x, y)
}

fn middle(r: UiRect) -> (f32, f32) {
    (r.cx(), r.cy())
}

fn kind_now(panel: &EmojiPanel<'_>) -> Option<Button> {
    panel.button_now().map(|i| panel.button(i).1)
}

#[test]
fn it_opens_at_the_faces_and_then_where_it_was_left() {
    let recent = ["\u{1F480}", "\u{1F602}"];
    let people = Kind::Group(EmojiGroup::ALL[0]);
    let mut first = panel(&recent);
    assert_eq!(kind_now(&first), Some(Button::Go(people)));
    assert_eq!(first.active, None);
    let part = *first.parts.iter().find(|part| part.kind == people).unwrap();
    assert_eq!(
        middle(first.cell(part.first).unwrap()),
        (36.0, 77.0),
        "as on macOS"
    );
    // The recent ones are over them, further apart.
    first.on_wheel(1000.0);
    assert_eq!(middle(first.cell(0).unwrap()), (36.0, 84.0));
    // A little under the start of the food, with one recent more by then.
    first.go_to(Kind::Group(EmojiGroup::ALL[2]));
    first.on_wheel(-2.0);
    let left = first.left().unwrap();
    assert_eq!(
        left,
        Left {
            kind: Kind::Group(EmojiGroup::ALL[2]),
            down: 68.0
        }
    );
    let again = panel_in(Language::EnUs, &["\u{1F480}"], Some(left), NOBODY);
    assert_eq!(again.left(), Some(left));
    let left = Left {
        kind: Kind::Symbols(1),
        down: 0.0,
    };
    let again = panel_in(Language::EnUs, &recent, Some(left), NOBODY);
    assert!(
        again.more && again.left() == Some(left),
        "the second page too"
    );
}

/// The first time the picker opens before the font has said what it has.
#[test]
fn what_the_font_turns_out_to_lack_is_no_longer_listed() {
    let mut panel = panel(&["\u{1F480}"]);
    let count = panel.cells.len();
    let at = |text: &str| emoji_at(text).unwrap().0;
    let shown = |panel: &EmojiPanel<'_>, text: &str| panel.cells.iter().any(|c| c.text == text);
    let pictures = panel.emojis.as_mut().unwrap();
    let mut shows: Vec<bool> = (0..emojis().len()).map(|at| pictures.shows(at)).collect();
    shows[at("\u{1F602}")] = false;
    pictures.asks_again(shows.into());
    let reached = panel.cells.iter().position(|c| c.text == "\u{1F680}");
    panel.active = reached;
    assert!(shown(&panel, "\u{1F602}"));
    assert!(panel.on_wake());
    assert!(!shown(&panel, "\u{1F602}") && shown(&panel, "\u{1F603}"));
    assert_eq!(panel.active, reached.map(|i| i - 1), "the rocket still");
    assert_eq!(panel.cells[panel.active.unwrap()].text, "\u{1F680}");
    // It is told once, and one that has everything changes nothing.
    let without = panel.cells.len();
    panel.on_wake();
    assert_eq!(panel.cells.len(), without);
    let all = vec![true; emojis().len()];
    panel.emojis.as_mut().unwrap().asks_again(all.into());
    panel.on_wake();
    assert_eq!((panel.cells.len(), without), (without, count - 1));
}

#[test]
fn the_arrows_go_through_every_group_and_back_to_the_field() {
    let mut panel = panel(&["\u{1F600}", "\u{1F680}"]);
    panel.on_wheel(1000.0);
    panel.on_key(VK_RIGHT.0);
    assert_eq!(panel.active, None, "the field's, until one goes down");
    panel.on_key(VK_DOWN.0);
    assert_eq!(panel.active, Some(0));
    panel.on_key(VK_RIGHT.0);
    assert_eq!(panel.active, Some(1));
    // Down from two recent ones: the same column of the first row of the next group.
    panel.on_key(VK_DOWN.0);
    assert_eq!(panel.active, Some(3));
    let mut steps = 0;
    while panel.step_rows(true) {
        steps += 1;
        assert!(steps < 1000);
    }
    let last = panel.parts.len() - 1;
    assert_eq!(
        panel
            .parts
            .iter()
            .rposition(|p| p.first <= panel.active.unwrap()),
        Some(last)
    );
    panel.show_active();
    let r = panel.cell(panel.active.unwrap()).unwrap();
    assert!(
        r.y >= CELLS[0] && r.bottom() <= CELLS[1],
        "the last row is in view: {r:?}"
    );
    panel.on_key(VK_HOME.0);
    assert_eq!((panel.active, panel.scroll.target), (Some(0), 0.0));
    panel.on_key(VK_UP.0);
    assert_eq!(panel.active, None, "from the first row, the field");
    panel.on_key(VK_NEXT.0);
    assert!(panel.active.unwrap() > 24, "a page down");
    panel.on_key(VK_END.0);
    assert_eq!(panel.active, Some(panel.cells.len() - 1));
}

#[test]
fn typing_finds_some_and_the_one_gone_to_is_inserted() {
    for (lang, word) in [(Language::EnUs, "skull"), (Language::PtBr, "caveira")] {
        let mut panel = panel_in(lang, &[], None, NOBODY);
        typed(&mut panel, word);
        assert!(matches!(
            panel.parts[..],
            [Part {
                kind: Kind::Found,
                ..
            }]
        ));
        assert_eq!(panel.cell(0).unwrap().cy(), 75.5);
        // macOS chooses none by itself, and types none.
        assert!(
            matches!(panel.on_key(VK_RETURN.0), PanelAction::None),
            "{word}"
        );
        panel.on_key(VK_DOWN.0);
        let action = panel.on_key(VK_RETURN.0);
        assert_eq!(inserted(&mut panel, action), "\u{1F480}", "{word}");
        assert_eq!(panel.habits.recent, ["\u{1F480}"]);
    }
}

#[test]
fn escape_clears_the_search_and_then_closes() {
    let mut panel = panel(&[]);
    typed(&mut panel, "zzzzqq");
    assert!(
        panel.cells.is_empty() && panel.left().is_none(),
        "nothing has that name"
    );
    assert!(panel.thumb().is_none() && panel.button_now().is_none());
    assert!(matches!(panel.on_key(VK_RETURN.0), PanelAction::None));
    assert!(matches!(panel.on_key(VK_ESCAPE.0), PanelAction::Redraw));
    assert!(!panel.searching() && !panel.cells.is_empty());
    typed(&mut panel, "cat");
    let clear = middle(panel.clear().unwrap());
    click(&mut panel, clear);
    assert!(!panel.searching(), "the cross clears it too");
    assert!(matches!(
        panel.on_key(VK_ESCAPE.0),
        PanelAction::Close(PanelOutcome::Closed)
    ));
    assert!(panel.picked.is_none());
}

#[test]
fn each_button_goes_to_its_group_and_chooses_its_first() {
    for recent in [&[][..], &["\u{1F600}"][..]] {
        let mut panel = panel(recent);
        assert_eq!(
            panel.buttons(),
            10,
            "the recent ones have theirs with none in them"
        );
        for i in (1..9).rev() {
            let at = middle(panel.button_rect(i));
            click(&mut panel, at);
            assert_eq!(panel.button_now(), Some(i));
            let r = panel.cell(panel.active.unwrap()).unwrap();
            assert_eq!(middle(r), (36.0, 77.0), "{i}");
        }
        let at = middle(panel.button_rect(0));
        click(&mut panel, at);
        assert_eq!(
            (panel.scroll.target, panel.active),
            (0.0, recent.first().map(|_| 0))
        );
        // The wheel lights them up too.
        panel.on_wheel(-10_000.0);
        assert_eq!(panel.button_now(), Some(8));
        let last = panel.cell(panel.cells.len() - 1).unwrap();
        assert!((last.bottom() - REST).abs() <= 1.0);
        // From a search, a group is there again.
        typed(&mut panel, "cat");
        let at = middle(panel.button_rect(3));
        click(&mut panel, at);
        assert!(!panel.searching());
        assert_eq!(panel.button_now(), Some(3));
    }
}

#[test]
fn the_second_page_has_the_characters_and_a_way_back() {
    let mut panel = panel(&[]);
    let more = middle(panel.button_rect(9));
    click(&mut panel, more);
    assert!(panel.more && panel.cells.len() == emoji_symbols().iter().map(Vec::len).sum::<usize>());
    assert_eq!(middle(panel.cell(0).unwrap()), (30.0, 73.0));
    for i in (1..6).rev() {
        let at = middle(panel.button_rect(i));
        click(&mut panel, at);
        assert_eq!(panel.button_now(), Some(i));
    }
    assert_eq!(
        panel.name_of(Spot::Cell(0)).as_deref(),
        Some("REGISTERED SIGN")
    );
    let first = panel.cells[0].text.clone();
    let at = middle(panel.cell(0).unwrap());
    let action = click(&mut panel, at);
    assert_eq!(inserted(&mut panel, action), first);
    assert_eq!(
        panel.habits,
        EmojiHabits::default(),
        "the recent ones are emojis"
    );
    // The last button is for Settings, where Google's emojis are.
    let at = middle(panel.button_rect(6));
    assert!(matches!(click(&mut panel, at), PanelAction::Close(_)) && panel.asks_for_settings);
    let at = middle(panel.button_rect(0));
    click(&mut panel, at);
    assert!(!panel.more && panel.symbols.is_none());
    assert_eq!(
        kind_now(&panel),
        Some(Button::Go(Kind::Group(EmojiGroup::ALL[0])))
    );
}

#[test]
fn a_click_inserts_one_and_only_where_it_was_pressed() {
    let mut panel = panel(&[]);
    let (first, other) = (
        middle(panel.cell(0).unwrap()),
        middle(panel.cell(4).unwrap()),
    );
    panel.on_click(first.0, first.1);
    assert!(
        matches!(panel.on_release(other.0, other.1), PanelAction::Redraw),
        "let go elsewhere"
    );
    let text = panel.cells[4].text.clone();
    let action = click(&mut panel, other);
    assert_eq!(inserted(&mut panel, action), text);
}

#[test]
fn one_held_shows_its_skins_and_keeps_the_one_chosen() {
    let mut panel = panel(&["\u{1F44D}"]);
    panel.on_wheel(1000.0);
    let thumb = middle(panel.cell(0).unwrap());
    panel.on_click(thumb.0, thumb.1);
    assert_eq!(panel.alarm(), Some(HOLD_MS));
    assert_eq!(panel.alarm(), None, "the clock is set once");
    assert!(panel.on_alarm() && panel.tones.is_some());
    let (r, to) = panel.tones_rect().unwrap();
    assert_eq!(
        (r.x, r.w, r.cy(), to),
        (-1.0, 322.0, thumb.1 - 51.0, thumb.0)
    );
    // Let go off them they stay, and a click elsewhere puts only them away.
    panel.on_release(thumb.0, thumb.1);
    assert!(panel.tones.is_some());
    assert!(matches!(
        click(&mut panel, (200.0, 300.0)),
        PanelAction::Redraw
    ));
    assert!(panel.tones.is_none() && panel.picked.is_none());
    // Held again, and let go on one.
    panel.on_click(thumb.0, thumb.1);
    panel.on_alarm();
    let action = panel.on_release(TONE_X[4], r.cy());
    let text = emojis()[emoji_at("\u{1F44D}").unwrap().0].text(SkinTone::ALL[4]);
    assert_eq!(inserted(&mut panel, action), text);
    assert_eq!(panel.habits.recent[0], text);
    panel.list();
    let at = emoji_at("\u{1F44D}").unwrap().0;
    let toned = panel
        .cells
        .iter()
        .rfind(|cell| cell.at == Some(at))
        .unwrap();
    assert_eq!(toned.text, text, "it comes in that one from now on");
    assert_eq!(
        panel.cells[0].text, "\u{1F44D}",
        "a recent one stays as it was used"
    );

    // The same with keys. A face has no skin to choose.
    panel.on_key(VK_HOME.0);
    panel.on_key(VK_APPS.0);
    assert_eq!(
        panel.tones,
        Some(Tones {
            cell: 0,
            at: Some(0)
        })
    );
    panel.on_key(VK_RIGHT.0);
    let action = panel.on_key(VK_RETURN.0);
    assert_eq!(
        inserted(&mut panel, action),
        emojis()[at].text(SkinTone::ALL[1])
    );
    panel.on_key(VK_APPS.0);
    assert!(matches!(panel.on_key(VK_ESCAPE.0), PanelAction::Redraw) && panel.tones.is_none());
    panel.go_to(Kind::Group(EmojiGroup::ALL[0]));
    assert!(matches!(panel.on_key(VK_APPS.0), PanelAction::None));
}

#[test]
fn the_keyboard_reaches_the_buttons() {
    let mut panel = panel(&[]);
    panel.on_key(VK_TAB.0);
    assert_eq!(panel.button, Some(1));
    panel.on_key(VK_RIGHT.0);
    panel.on_key(VK_RETURN.0);
    assert_eq!(
        kind_now(&panel),
        Some(Button::Go(Kind::Group(EmojiGroup::ALL[1])))
    );
    panel.on_key(VK_END.0);
    panel.on_key(VK_SPACE.0);
    assert!(!panel.on_char(' '), "the space was for the button");
    assert!(panel.more);
    assert_eq!(panel.button(panel.button.unwrap()).1, Button::Back);
    panel.on_key(VK_SPACE.0);
    assert!(!panel.more);
    assert_eq!(panel.button(panel.button.unwrap()).1, Button::More);
    typed(&mut panel, "a");
    assert_eq!(panel.button, None, "a letter is for the field");
}

#[test]
fn what_the_pointer_rests_on_has_its_name() {
    let mut panel = panel_in(Language::PtBr, &[], None, NOBODY);
    let at = middle(panel.cell(0).unwrap());
    panel.on_hover(Some(at));
    assert_eq!(panel.alarm(), Some(REST_MS));
    panel.on_hover(Some((at.0 + 3.0, at.1)));
    assert_eq!(panel.alarm(), None, "still on the same one");
    assert!(panel.on_alarm());
    assert_eq!(
        panel.name.as_ref().unwrap().text,
        emoji_names(Language::PtBr).name(panel.cells[0].at.unwrap())
    );
    // Never past the window, wherever the pointer is.
    let mut buf = vec![0u32; 320 * 444];
    for (x, y) in [(300.0, 80.0), (300.5, 430.0), (22.0, 430.0)] {
        let spot = panel.spot(x, y).unwrap();
        panel.on_hover(Some((x, y)));
        panel.on_alarm();
        assert_eq!(panel.name.as_ref().map(|name| name.of), Some(spot));
        draw_panel_offscreen(
            &mut panel,
            &mut buf,
            (320, 444),
            (0.0, 0.0),
            1.0,
            false,
            None,
        );
        let r = panel.loose_part().unwrap();
        assert!(
            r.x >= -PAD && r.right() <= WIDTH + PAD && r.bottom() <= HEIGHT + PAD,
            "{r:?}"
        );
        assert!(!r.contains(x, y));
    }
    panel.on_hover(None);
    assert!(panel.name.is_none() && !panel.on_alarm());
}

#[test]
fn the_scroll_bar_pages_and_drags_and_the_wheel_comes_to_rest() {
    let mut panel = panel(&[]);
    let x = TRACK[0] + 5.0;
    click(&mut panel, (x, 380.0));
    assert!((panel.scroll.target - 341.0).abs() < 1.0, "a page down");
    let thumb = panel.thumb().unwrap();
    assert_eq!(thumb.h, THUMB, "never too small to take hold of");
    panel.on_click(x, thumb.cy());
    assert_eq!(panel.pressed, Some(Spot::Thumb));
    assert!(panel.on_drag(x, 500.0));
    assert_eq!(panel.scroll.value, panel.scroll_end());
    panel.on_release(x, 500.0);
    panel.scroll.target = 0.0;
    let mut frames = 0;
    while panel.is_animating() {
        panel.animate_dirty(FRAME);
        frames += 1;
        assert!(frames < 120, "it never rests");
    }
    assert!(matches!(panel.animate_dirty(FRAME), ContentDirty::None));
}

#[test]
fn it_is_typed_as_the_card_starts_to_go() {
    let typed = RefCell::new(Vec::new());
    let insert = |text: String| typed.borrow_mut().push(text);
    let mut panel = panel_in(Language::EnUs, &[], None, &insert);
    let first = middle(panel.cell(0).unwrap());
    click(&mut panel, first);
    assert!(typed.borrow().is_empty());
    assert!(panel.on_close().is_none(), "with the animations off it only fades");
    assert_eq!(typed.borrow().len(), 1, "once, before the card is gone");
    panel.moves.calm = false;
    assert_eq!(panel.on_close(), Some(CLOSING));
    assert_eq!(typed.borrow().len(), 1);
    // The one picked leaps out; with none, the glass takes everything along.
    assert!(matches!(panel.animate_dirty(0.0), ContentDirty::All));
    panel.picked_from = None;
    let mut last = 1.0;
    while panel.is_animating() {
        assert!(
            matches!(panel.animate_dirty(FRAME), ContentDirty::None),
            "the glass alone moves"
        );
        let Shrink { to, zoom, alpha, .. } = panel.glass_shrink().unwrap();
        assert_eq!(to, [160.0, -11.0], "to the arrow's tip");
        assert!(zoom <= last && zoom >= SMALLEST - 0.001 && (0.0..=1.0).contains(&alpha));
        last = zoom;
    }
    assert!((last - SMALLEST).abs() < 0.001);
}

/// The picker with its animations, which tests do without otherwise.
fn lively() -> EmojiPanel<'static> {
    let mut panel = panel(&["\u{1F44D}"]);
    panel.moves.calm = false;
    panel
}

/// Draws, and goes on until nothing moves: how many frames that took.
fn frames_to_rest(panel: &mut EmojiPanel<'_>) -> usize {
    let mut buf = vec![0u32; 384 * 516];
    draw_panel_offscreen(panel, &mut buf, (384, 516), (PAD, ARROW_PAD), 1.0, false, None);
    let mut frames = 0;
    while panel.is_animating() {
        panel.animate_dirty(FRAME);
        frames += 1;
        assert!(frames < 200, "it never rests");
    }
    frames
}

#[test]
fn it_pours_out_of_its_arrow_and_comes_to_rest() {
    let mut panel = lively();
    panel.on_open(true, (0, 0));
    let first = panel.glass_shrink().expect("it begins small");
    assert_eq!(first.to, [160.0, -11.0], "at the arrow's tip");
    assert!(first.zoom < 0.1 && first.alpha == 0.0 && first.drop > 0.8, "a drop");
    let (mut widest, mut lags) = (0.0f32, false);
    let mut frames = 0;
    while let Some(now) = panel.glass_shrink() {
        assert!(now.zoom > 0.0 && (0.0..=1.0).contains(&now.alpha));
        lags |= now.stretch[1] > 1.05 && now.stretch[0] == 1.0;
        widest = widest.max(now.zoom);
        panel.animate_dirty(FRAME);
        frames += 1;
        assert!(frames < 100, "within a second");
    }
    assert!(lags, "it is taller before it is wide");
    // Past its size, and never past the window's room for it.
    assert!((1.005..1.05).contains(&widest), "{widest}");
    frames_to_rest(&mut panel);
    assert!(matches!(panel.animate_dirty(FRAME), ContentDirty::None));

    // With the animations off all of it is there in the first frame.
    let mut calm = lively();
    calm.on_open(false, (0, 0));
    assert!(calm.glass_shrink().is_none() && frames_to_rest(&mut calm) == 0);
    // And closed on its way, it goes from where it was.
    let mut hasty = lively();
    hasty.on_open(true, (0, 0));
    hasty.animate_dirty(FRAME);
    let was = hasty.glass_shrink().unwrap().zoom;
    assert!(hasty.on_close().is_some());
    assert!((hasty.glass_shrink().unwrap().zoom - was).abs() < 1.0e-3);
}

#[test]
fn whatever_moves_comes_to_rest() {
    let mut panel = lively();
    frames_to_rest(&mut panel);
    let (first, second) = (middle(panel.cell(13).unwrap()), middle(panel.cell(14).unwrap()));
    // What is pointed at is larger, and only its place is drawn for it.
    panel.on_hover(Some(first));
    assert!(panel.is_animating());
    let ContentDirty::Rect(r) = panel.animate_dirty(FRAME) else {
        panic!("only the cell's place");
    };
    assert!(r.contains(first.0, first.1) && !r.contains(second.0, second.1), "{r:?}");
    assert!(frames_to_rest(&mut panel) > 3);
    assert!(panel.moves.lift(Spot::Cell(13)) > 1.1);
    panel.on_click(first.0, first.1);
    frames_to_rest(&mut panel);
    assert!(panel.moves.lift(Spot::Cell(13)) < 1.1, "and smaller while it is held");
    panel.on_release(200.0, 300.0);
    panel.on_hover(None);
    frames_to_rest(&mut panel);
    assert_eq!(panel.moves.lift(Spot::Cell(13)), 1.0);
    // Each of these moves, and rests with the pill or the page where it is to be.
    for key in [VK_DOWN.0, VK_RIGHT.0, VK_DOWN.0, VK_TAB.0, VK_TAB.0, VK_NEXT.0] {
        panel.on_key(key);
        assert!(frames_to_rest(&mut panel) > 3, "{key:#x}");
    }
    let pill = panel.pill(panel.active.unwrap()).unwrap();
    let (now, there) = panel.moves.pill.now().unwrap();
    assert_eq!((now.cx(), now.cy() - panel.slid(), there), (pill.cx(), pill.cy(), 1.0));
    for i in [3, 9, 0] {
        let at = middle(panel.button_rect(i));
        click(&mut panel, at);
        assert!(frames_to_rest(&mut panel) > 3, "{i}");
    }
    // A search, its cross and the skins. What it still finds glides to its new place.
    typed(&mut panel, "thumb");
    assert!(frames_to_rest(&mut panel) > 3);
    let before = panel.cell(1).unwrap();
    let second = panel.cells[1].text.clone();
    typed(&mut panel, "s down");
    // It goes on from there however fast one types; what was never seen has no place to come from.
    let now = panel.cells.iter().position(|cell| cell.text == second).unwrap();
    let r = panel.cell(now).unwrap();
    assert_eq!(panel.moves.still(now), Some((before.x - r.x, before.y - r.y)));
    assert!(frames_to_rest(&mut panel) > 3 && panel.moves.still(now).is_none());
    panel.turn(true);
    assert!(panel.seen(0.0).all(|i| panel.moves.still(i).is_none()));
    assert!(frames_to_rest(&mut panel) > 3);
    panel.turn(false);
    frames_to_rest(&mut panel);
    typed(&mut panel, "thumbs");
    panel.on_key(VK_DOWN.0);
    panel.on_key(VK_APPS.0);
    assert!(panel.tones.is_some() && frames_to_rest(&mut panel) > 3);
    assert!(panel.loose_part().is_some());
    panel.on_key(VK_ESCAPE.0);
    assert!(panel.loose_part().is_some(), "it is still going");
    frames_to_rest(&mut panel);
    assert!(panel.loose_part().is_none());
    panel.on_key(VK_ESCAPE.0);
    frames_to_rest(&mut panel);
    // The wheel past the end pulls the page along a little.
    panel.on_wheel(1000.0);
    frames_to_rest(&mut panel);
    panel.on_wheel(3.0);
    let mut most = 0.0f32;
    while panel.is_animating() {
        panel.animate_dirty(FRAME);
        most = most.max(-panel.slid());
    }
    assert!((4.0..40.0).contains(&most) && panel.slid() == 0.0, "{most}");
}

/// The hand of a live test: it plays with the panel by messages posted to it, from a thread of its
/// own. It takes no focus and leaves the pointer alone.
pub(in crate::glass_panels) struct Hand(isize);

impl Hand {
    /// The panel of this process, once it is up.
    pub(in crate::glass_panels) fn on_the_panel() -> Self {
        use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetWindowThreadProcessId};
        let since = Instant::now();
        let mut found = None;
        loop {
            // SAFETY: Only asks.
            found = unsafe {
                FindWindowExW(None, found, windows::core::w!("MakoShellGlassPanel"), None)
            }
            .ok();
            let mut pid = 0;
            if let Some(hwnd) = found {
                // SAFETY: As above.
                unsafe { GetWindowThreadProcessId(hwnd, Some(&raw mut pid)) };
                if pid == std::process::id() {
                    return Self(hwnd.0 as isize);
                }
            } else {
                assert!(since.elapsed() < Duration::from_secs(10), "it never opened");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    fn post(&self, msg: u32, w: usize, l: isize) {
        let hwnd = HWND(self.0 as *mut c_void);
        // SAFETY: Plain messages to this test's own window.
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                Some(hwnd),
                msg,
                WPARAM(w),
                LPARAM(l),
            )
        }
        .unwrap();
    }

    pub(in crate::glass_panels) fn wait(&self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }

    /// `x`, `y` of the card, in a message.
    fn at(x: f32, y: f32) -> isize {
        let (x, y) = ((x + PAD) as i32, (y + ARROW_PAD) as i32);
        ((y << 16) | (x & 0xFFFF)) as isize
    }

    pub(in crate::glass_panels) fn point(&self, x: f32, y: f32) {
        self.post(windows::Win32::UI::WindowsAndMessaging::WM_MOUSEMOVE, 0, Self::at(x, y));
    }

    fn click(&self, x: f32, y: f32) {
        use windows::Win32::UI::WindowsAndMessaging::{WM_LBUTTONDOWN, WM_LBUTTONUP};
        self.post(WM_LBUTTONDOWN, 1, Self::at(x, y));
        self.post(WM_LBUTTONUP, 0, Self::at(x, y));
    }

    pub(in crate::glass_panels) fn wheel(&self, notches: i32) {
        let turned = ((notches * 120) as usize & 0xFFFF) << 16;
        self.post(windows::Win32::UI::WindowsAndMessaging::WM_MOUSEWHEEL, turned, 0);
    }

    pub(in crate::glass_panels) fn key(&self, vk: u16) {
        self.post(windows::Win32::UI::WindowsAndMessaging::WM_KEYDOWN, vk as usize, 0);
    }

    pub(in crate::glass_panels) fn type_in(&self, text: &str) {
        for ch in text.encode_utf16() {
            self.post(windows::Win32::UI::WindowsAndMessaging::WM_CHAR, ch as usize, 0);
            self.wait(60);
        }
    }
}

/// The picker with `face` on the display left of the main one, played with by `hand` until it
/// closes: what was picked and how long the card took to go. `None` with no such display. Film it
/// with `ffmpeg -f lavfi -i ddagrab=output_idx=1`.
fn live(face: Face, hand: fn(&Hand)) -> Option<(Option<String>, Duration)> {
    use crate::dcomp::DCompContext;
    use crate::dock_capture::CaptureSource;
    let displays = crate::dpi::all_monitors_metrics();
    let second = displays
        .iter()
        .map(|m| m.metrics)
        .find(|m| m.screen_rect.x < 0)?;
    let _com = crate::tracker::ComStaGuard::init();
    let screen = second.screen_rect;
    let pointer = pointer_box((screen.x + 600, screen.y + 120), 1.0);
    let ctx = DCompContext::new().unwrap();
    let capture = CaptureSource::start(&ctx).unwrap();
    std::thread::sleep(Duration::from_millis(600));
    let played = std::thread::spawn(move || hand(&Hand::on_the_panel()));
    let picked = RefCell::new(None);
    let insert = |text: String| *picked.borrow_mut() = Some((text, Instant::now()));
    let size = (WIDTH as i32, HEIGHT as i32);
    let mut panel = EmojiPanel::new(
        (Language::PtBr, 1.0, true),
        Some(place(pointer, screen, size, 1.0)),
        EmojiHabits::default(),
        face,
        None,
        &insert,
    );
    panel.moves.calm = system_prefers_reduced_motion();
    let backdrop = GlassBackdropContext {
        dcomp_ctx: Some(&ctx),
        capture_source: Some(&capture),
        dock_material: true,
        ..Default::default()
    };
    run_glass_panel(
        (screen.x, screen.y),
        AnchorPlacement::Below,
        true,
        screen,
        &DockTheme::dark(),
        1.0,
        backdrop,
        &[],
        None,
        &mut panel,
        None,
    );
    let gone = Instant::now();
    played.join().unwrap();
    let picked = picked.take();
    let took = picked.as_ref().map_or(Duration::ZERO, |(_, at)| gone - *at);
    Some((picked.map(|(text, _)| text), took))
}

/// Google's emojis when `MAKO_EMOJI_FONT` is their file, or Windows'.
fn face_asked() -> Face {
    std::env::var_os("MAKO_EMOJI_FONT").map_or(Face::Windows, |file| Face::File(file.into()))
}

/// Opened, paged, its skins, a search and one picked.
#[test]
#[ignore = "shows a window on the second display"]
fn emoji_picker_live() {
    use windows::Win32::UI::WindowsAndMessaging::{WM_RBUTTONDOWN, WM_RBUTTONUP};
    let done = live(face_asked(), |hand| {
        hand.wait(1200);
        for _ in 0..4 {
            hand.wheel(-1);
            hand.wait(120);
        }
        hand.wait(700);
        for x in [36.0, 84.0, 132.0, 180.0, 228.0, 276.0] {
            hand.point(x, 200.0);
            hand.wait(90);
        }
        hand.wait(500);
        hand.click(84.0, BAR_Y);
        hand.wait(800);
        hand.click(BAR_X[1], BAR_Y);
        hand.wait(800);
        hand.click(19.5, BAR_Y);
        hand.wait(300);
        hand.type_in("polegar");
        hand.wait(500);
        hand.post(WM_RBUTTONDOWN, 2, Hand::at(36.0, 75.0));
        hand.post(WM_RBUTTONUP, 0, Hand::at(36.0, 75.0));
        hand.wait(900);
        hand.key(VK_RIGHT.0);
        hand.wait(300);
        hand.key(VK_RETURN.0);
    });
    let Some((text, took)) = done else {
        eprintln!("no display left of the main one");
        return;
    };
    let text = text.expect("nothing was typed");
    println!("typed {text}, and gone {took:?} later");
    assert!(text.starts_with(['\u{1F44D}', '\u{1F44E}']), "{text}");
}

/// The wheel turned fast, all the way down and up again: the frames are in Mako's log, as
/// `panel_frames`.
#[test]
#[ignore = "shows a window on the second display"]
fn emoji_scroll_live() {
    let done = live(face_asked(), |hand| {
        hand.wait(900);
        for way in [-1, 1] {
            for _ in 0..60 {
                hand.wheel(way * 3);
                hand.wait(50);
            }
            hand.wait(700);
        }
        hand.key(VK_ESCAPE.0);
    });
    assert!(done.is_none_or(|(picked, _)| picked.is_none()));
}

/// How long a frame of the scroll takes to draw, and how many of its emojis are not there yet, with
/// Windows' emojis and, when `MAKO_EMOJI_FONT` is their file, with Google's. No window. In release:
/// `cargo test --release -p platform-windows emoji_scroll_times -- --ignored --nocapture`
#[test]
#[ignore = "measures, for a while"]
fn emoji_scroll_times() {
    let noto = std::env::var_os("MAKO_EMOJI_FONT").map(PathBuf::from);
    let faces = [Some(Face::Windows), noto.map(Face::File)];
    for (face, scale) in faces.into_iter().flatten().flat_map(|f| [(f.clone(), 1.0f32), (f, 2.0)]) {
        let name = if face == Face::Windows { "Windows" } else { "Google" };
        let since = Instant::now();
        let arrow = Arrow { side: Side::Top, at: 158.0 };
        let mut panel = EmojiPanel::new(
            (Language::PtBr, scale, true),
            Some(((0, 0), arrow)),
            EmojiHabits::default(),
            face,
            None,
            NOBODY,
        );
        println!("{name} {scale}x: opens in {:?}, {} emojis", since.elapsed(), panel.cells.len());
        for pass in ["first time", "again"] {
            panel.scroll_at(0.0);
            let (w, h) = ((WIDTH * scale) as usize, (HEIGHT * scale) as usize);
            let mut buf = vec![0u32; w * h];
            let (mut times, mut late, mut shown) = (Vec::new(), 0usize, 0usize);
            // Three lines of the wheel every 60 ms, at 120 frames a second, for three seconds.
            for frame in 0..360 {
                let start = Instant::now();
                if frame % 7 == 0 {
                    panel.scroll.target =
                        (panel.scroll.target + 3.0 * WHEEL_LINE * scale).min(panel.scroll_end());
                }
                panel.scroll.step(1.0 / 120.0, 420.0, 1.0);
                buf.fill(0);
                draw_panel_offscreen(&mut panel, &mut buf, (w, h), (0.0, 0.0), scale, true, None);
                times.push(start.elapsed().as_secs_f32() * 1000.0);
                let pictures = panel.emojis.as_ref().unwrap();
                for i in panel.seen(0.0) {
                    shown += 1;
                    late += usize::from(matches!(pictures.get(&panel.cells[i].text), Picture::Waiting));
                }
                if let Some(rest) = Duration::from_micros(8333).checked_sub(start.elapsed()) {
                    std::thread::sleep(rest);
                }
            }
            let first = times[..3].to_vec();
            times.sort_by(f32::total_cmp);
            let at = |part: f32| times[((times.len() - 1) as f32 * part) as usize];
            println!(
                "  {pass}: draws in {:.2} ms (95 %: {:.2}, worst {:.2}), the first {first:.2?}; {:.0} % of what is seen is not there",
                at(0.5), at(0.95), at(1.0), late as f32 * 100.0 / shown as f32
            );
        }
    }
}

fn drawn(panel: &mut EmojiPanel<'_>, scale: f32, dark: bool) {
    let (w, h) = (
        (WIDTH * scale).round() as usize,
        (HEIGHT * scale).round() as usize,
    );
    let mut buf = vec![0u32; w * h];
    let since = Instant::now();
    loop {
        draw_panel_offscreen(panel, &mut buf, (w, h), (0.0, 0.0), scale, dark, None);
        let waits = |i: usize| {
            let cell = &panel.cells[i];
            let of = if cell.at.is_some() {
                &panel.emojis
            } else {
                &panel.symbols
            };
            matches!(of.as_ref().unwrap().get(&cell.text), Picture::Waiting)
        };
        let tones = panel.tones.and_then(|tones| panel.cells[tones.cell].at);
        let mut tones = tones
            .into_iter()
            .flat_map(|at| SkinTone::ALL.map(|tone| emojis()[at].text(tone)));
        let pictures = panel.emojis.as_ref().unwrap();
        if !panel.seen(0.0).any(waits)
            && !tones.any(|text| matches!(pictures.get(&text), Picture::Waiting))
        {
            return;
        }
        assert!(
            since.elapsed() < Duration::from_secs(20),
            "the pictures never came"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The picker over a desktop, through the real glass shader (headless, no window), as
/// `emoji-*.png`; with Google's emojis too when `MAKO_EMOJI_FONT` is their file.:
/// `MAKO_PANEL_SNAPSHOT_DIR=<dir> cargo test -p platform-windows emoji_picker_snapshot -- --ignored`
#[test]
#[ignore = "writes PNG snapshots for manual review"]
fn emoji_picker_snapshot() {
    use crate::glass_menu::gpu::tests::HeadlessMenuGpu;
    let Some(dir) = std::env::var_os("MAKO_PANEL_SNAPSHOT_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let noto = std::env::var_os("MAKO_EMOJI_FONT").map(PathBuf::from);
    let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
    let recent = [
        "\u{1F480}",
        "\u{1F602}",
        "\u{2764}\u{FE0F}",
        "\u{1F44D}\u{1F3FD}",
        "\u{1F1E7}\u{1F1F7}",
    ];
    type Set = fn(&mut EmojiPanel<'_>);
    let thumb = |panel: &mut EmojiPanel<'_>| {
        let at = emoji_at("\u{1F44E}").unwrap().0;
        let cell = panel
            .cells
            .iter()
            .position(|cell| cell.at == Some(at))
            .unwrap();
        panel.scroll_at(panel.cell(cell).unwrap().cy() + panel.scroll.value - 300.0 * panel.scale);
        cell
    };
    let states: [(&str, Language, Set); 8] = [
        ("opened", Language::PtBr, |_| {}),
        ("recent", Language::PtBr, |panel| panel.go_to(Kind::Recent)),
        ("tones", Language::PtBr, |_| {}),
        ("name", Language::PtBr, |_| {}),
        ("symbols", Language::PtBr, |panel| panel.turn(true)),
        ("search", Language::PtBr, |panel| typed(panel, "gato")),
        ("nothing", Language::PtBr, |panel| typed(panel, "zzqx")),
        ("keys", Language::DeDe, |panel| _ = panel.on_key(VK_TAB.0)),
    ];
    for (theme_name, theme) in [("light", DockTheme::light()), ("dark", DockTheme::dark())] {
        for scale in [1.0f32, 2.0] {
            for (name, lang, set) in &states {
                for face in [Some(Face::Windows), noto.clone().map(Face::File)]
                    .into_iter()
                    .flatten()
                {
                    let google = matches!(face, Face::File(_));
                    if google && !matches!(*name, "opened" | "tones") {
                        continue;
                    }
                    let habits = EmojiHabits {
                        recent: recent.map(String::from).to_vec(),
                        ..EmojiHabits::default()
                    };
                    let dark = theme.mode.is_dark();
                    let arrow = Arrow {
                        side: Side::Top,
                        at: 158.0 * scale,
                    };
                    let mut panel = EmojiPanel::new(
                        (*lang, scale, dark),
                        Some(((0, 0), arrow)),
                        habits,
                        face,
                        None,
                        NOBODY,
                    );
                    set(&mut panel);
                    if *name == "tones" {
                        let cell = thumb(&mut panel);
                        panel.open_tones(cell, false);
                    }
                    if *name == "name" {
                        let cell = thumb(&mut panel);
                        panel.on_hover(Some(middle(panel.cell(cell).unwrap())));
                        panel.on_alarm();
                    }
                    drawn(&mut panel, scale, dark);
                    let margin = (40.0 * scale).round();
                    let side = |dip: f32| ((dip * scale).round() + margin * 2.0) as u32;
                    let (w, h) = (side(WIDTH), side(HEIGHT));
                    let backdrop = desktop_backdrop(w, h);
                    let rgb = render_panel_glass(
                        &gpu,
                        &mut panel,
                        scale,
                        &theme,
                        (w, h),
                        margin,
                        &backdrop,
                        0.0,
                        1.0,
                    );
                    let whose = if google { "-google" } else { "" };
                    let file = dir.join(format!("emoji-{name}{whose}-{theme_name}-{scale}x.png"));
                    std::fs::write(file, crate::test_png::encode_png(w, h, &rgb)).unwrap();
                }
            }
        }
    }
}

/// What moves, frame by frame, side by side: `emoji-moves-*.png`, as `emoji_picker_snapshot` does.
#[test]
#[ignore = "writes PNG snapshots for manual review"]
fn emoji_moves_snapshot() {
    use crate::glass_menu::gpu::tests::HeadlessMenuGpu;
    let Some(dir) = std::env::var_os("MAKO_PANEL_SNAPSHOT_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
    type Act = fn(&mut EmojiPanel<'_>);
    // At 120 frames a second.
    let acts: [(&str, Act, [u32; 6]); 6] = [
        ("opens", |panel| panel.on_open(true, (0, 0)), [3, 6, 9, 13, 20, 34]),
        ("group", |panel| panel.go_to(Kind::Group(EmojiGroup::ALL[2])), [2, 6, 12, 20, 30, 60]),
        ("symbols", |panel| panel.turn(true), [2, 5, 8, 12, 18, 40]),
        ("search", |panel| typed(panel, "gato"), [1, 3, 6, 10, 16, 40]),
        (
            "points",
            |panel| panel.on_hover(Some(middle(panel.cell(14).unwrap()))),
            [1, 3, 6, 9, 14, 40],
        ),
        (
            "picks",
            |panel| {
                panel.pick_cell(14);
                panel.on_close();
            },
            [1, 4, 7, 10, 13, 16],
        ),
    ];
    for (theme_name, theme) in [("light", DockTheme::light()), ("dark", DockTheme::dark())] {
        for (name, act, frames) in &acts {
            let dark = theme.mode.is_dark();
            let arrow = Arrow {
                side: Side::Top,
                at: 158.0,
            };
            let mut panel = EmojiPanel::new(
                (Language::PtBr, 1.0, dark),
                Some(((0, 0), arrow)),
                EmojiHabits::default(),
                face_asked(),
                None,
                NOBODY,
            );
            drawn(&mut panel, 1.0, dark);
            panel.moves.calm = false;
            act(&mut panel);
            let (w, h) = ((WIDTH + 80.0) as u32, (HEIGHT + 80.0) as u32);
            let backdrop = desktop_backdrop(w, h);
            let row = (w * 3) as usize;
            let mut strip = vec![0u8; row * h as usize * frames.len()];
            let mut now = 0;
            for (n, &frame) in frames.iter().enumerate() {
                while now < frame {
                    panel.animate_dirty(1.0 / 120.0);
                    now += 1;
                }
                drawn(&mut panel, 1.0, dark);
                let rgb = render_panel_glass(
                    &gpu,
                    &mut panel,
                    1.0,
                    &theme,
                    (w, h),
                    40.0,
                    &backdrop,
                    0.0,
                    1.0,
                );
                for (y, line) in rgb.chunks_exact(row).enumerate() {
                    let at = (y * frames.len() + n) * row;
                    strip[at..at + row].copy_from_slice(line);
                }
            }
            let file = dir.join(format!("emoji-moves-{name}-{theme_name}.png"));
            let png = crate::test_png::encode_png(w * frames.len() as u32, h, &strip);
            std::fs::write(file, png).unwrap();
        }
    }
}
