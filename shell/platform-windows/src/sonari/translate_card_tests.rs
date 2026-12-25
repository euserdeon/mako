use mako_ui::canvas::Canvas;
use shell_core::Language;
use shell_core::i18n::sonari_strings_in;
use shell_ports::FontSourcePort;

use super::*;

const FIELD: RectF = RectF { x: 900.0, y: 10.0, width: 24.0, height: 20.0 };
const ALL: [Part; 6] = [Part::From, Part::Turn, Part::Into, Part::Action, Part::Cancel, Part::More];

fn texts() -> TextEngine {
    TextEngine::from_system_fonts(&crate::finder_fonts::Win32FontSource.load_ui_fonts())
}

fn say(stage: Stage) -> Say {
    Say { site: "nytimes.com".into(), from: Some("en"), picked: false, into: "pt", stage, can: true, missing: None, here: 0.0, trouble: None }
}

/// All it may come to say.
pub(in super::super) fn every(from: &'static str, into: &'static str) -> Vec<Say> {
    let base = |stage: Stage| Say { from: Some(from), into, ..say(stage) };
    vec![
        base(Stage::Written),
        Say { picked: true, missing: Some(128), ..base(Stage::Written) },
        Say { here: 1.0, missing: Some(128), ..base(Stage::Fetching) },
        base(Stage::Working),
        base(Stage::Shown),
        Say { trouble: Some(Trouble::Page), ..base(Stage::Written) },
        Say { trouble: Some(Trouble::Fetching), missing: Some(128), ..base(Stage::Written) },
        Say { can: false, from: Some(into), ..base(Stage::Written) },
        Say { can: false, from: None, ..base(Stage::Written) },
    ]
}

fn lay(text: &mut TextEngine, say: &Say, s: f32) -> Geom {
    let button = RectF::new(FIELD.x * s, FIELD.y * s, FIELD.width * s, FIELD.height * s);
    geometry(text, sonari_strings_in(Language::PtBr), true, say, button, 40.0 * s, 1200.0 * s, s)
}

#[test]
fn each_part_answers_where_it_is_and_none_is_over_another() {
    let mut text = texts();
    for s in [1.0, 1.25, 1.5, 2.0] {
        for say in every("en", "pt") {
            let geom = lay(&mut text, &say, s);
            for part in ALL {
                let at = geom.place(part);
                let (x, y) = (geom.layer.x + at.center_x(), geom.layer.y + at.center_y());
                // What gives a download up is where the button is otherwise.
                let there = match part {
                    Part::Cancel | Part::Action => [Part::Action, Part::Cancel].into_iter().find(|part| say.answers(*part)),
                    _ => say.answers(part).then_some(part),
                };
                if matches!(part, Part::Cancel | Part::Action) && !say.answers(part) {
                    assert_ne!(geom.part_at(&say, x, y), Some(part));
                    continue;
                }
                assert_eq!(geom.part_at(&say, x, y), there, "{part:?} of {say:?}");
                assert!(at.x >= geom.panel.x && at.right() <= geom.panel.right() && at.bottom() <= geom.panel.bottom(), "{part:?}");
            }
            assert!(geom.from.right() < geom.turn.x && geom.turn.right() < geom.into.x);
            assert_eq!(geom.from.width, geom.into.width);
        }
    }
}

#[test]
fn it_is_as_tall_while_a_page_goes_over_and_stays_in_the_window() {
    let mut text = texts();
    for lang in Language::ALL {
        for (from, into) in [("en", "pt"), ("no", "zh_hant")] {
            let base = Say { from: Some(from), into, ..say(Stage::Written) };
            let states = [Stage::Written, Stage::Working, Stage::Shown].map(|stage| Say { stage, ..base.clone() });
            let bringing = [Stage::Written, Stage::Fetching].map(|stage| Say { stage, missing: Some(34), ..base.clone() });
            for all in [&states[..], &bringing[..]] {
                let places: Vec<(f32, RectF)> = all
                    .iter()
                    .map(|say| {
                        let geom = geometry(&mut text, sonari_strings_in(lang), true, say, FIELD, 40.0, 1200.0, 1.0);
                        (geom.panel.height, geom.plate)
                    })
                    .collect();
                assert!(places.iter().all(|place| *place == places[0]), "{lang:?} {places:?}");
            }
        }
    }
    let t = sonari_strings_in(Language::PtBr);
    for (x, width) in [(4.0, 1200.0), (1180.0, 1200.0), (300.0, 480.0)] {
        let at = geometry(&mut text, t, true, &say(Stage::Written), RectF::new(x, 10.0, 24.0, 20.0), 40.0, width, 1.0).in_window();
        assert!(at.x >= MARGIN && at.right() <= width - MARGIN, "{at:?}");
    }
    // In the middle of its button where there is room.
    let at = lay(&mut text, &say(Stage::Written), 1.0).in_window();
    assert_eq!(at.center_x(), FIELD.center_x());
}

#[test]
fn only_what_can_be_done_is_offered() {
    let which = |say: &Say| parts(say);
    assert_eq!(which(&say(Stage::Written)), [Part::From, Part::Turn, Part::Into, Part::Action, Part::More]);
    assert_eq!(which(&say(Stage::Shown)), [Part::From, Part::Turn, Part::Into, Part::Action, Part::More]);
    // It goes back to what it was while it is still being done, too.
    assert_eq!(which(&say(Stage::Working)), [Part::From, Part::Turn, Part::Into, Part::Action, Part::More]);
    assert_eq!(which(&say(Stage::Fetching)), [Part::From, Part::Into, Part::Cancel, Part::More]);
    let own = Say { can: false, from: Some("pt"), ..say(Stage::Written) };
    assert_eq!(which(&own), [Part::From, Part::Into, Part::More]);
}

#[test]
fn the_keyboard_goes_round_and_back() {
    let say = say(Stage::Written);
    let mut at = None;
    let met: Vec<Part> = (0..5).filter_map(|_| { at = beside(&say, at, 1); at }).collect();
    assert_eq!(met, parts(&say));
    assert_eq!(beside(&say, at, 1), Some(Part::From));
    assert_eq!(beside(&say, Some(Part::From), -1), Some(Part::More));
    assert_eq!(beside(&say, None, -1), Some(Part::More));
}

#[test]
fn the_light_goes_over_and_then_nothing_moves() {
    let mut card = Card::new(1, &say(Stage::Written));
    card.follow(&say(Stage::Written));
    assert!(!card.moving());
    // It turns for as long as the page is being translated.
    card.follow(&say(Stage::Working));
    for _ in 0..600 {
        assert!(card.step(1.0 / 120.0, MotionPreference::Full));
    }
    assert!(card.moving() && card.side.value == 1.0 && card.turn.value == 1.0);
    card.follow(&say(Stage::Shown));
    assert!(!card.moving() && !card.step(1.0 / 120.0, MotionPreference::Full));
    // Back the other way, the arrows go on the same one.
    card.follow(&say(Stage::Written));
    let mut frames = 0;
    while card.moving() {
        card.step(1.0 / 120.0, MotionPreference::Full);
        frames += 1;
        assert!(frames < 240, "it does not settle");
    }
    assert_eq!((card.side.value, card.turn.value), (0.0, 2.0));
}

#[test]
fn a_page_that_never_says_it_is_done_does_not_keep_it_turning() {
    let mut card = Card::new(1, &say(Stage::Working));
    for _ in 0..40 {
        card.follow(&say(Stage::Working));
        card.step(1.0, MotionPreference::Full);
    }
    card.follow(&say(Stage::Working));
    assert!(!card.moving());
}

#[test]
fn with_less_motion_it_is_there_at_once_and_asks_for_no_frames() {
    let mut card = Card::new(1, &say(Stage::Written));
    card.follow(&say(Stage::Working));
    card.step(1.0 / 120.0, MotionPreference::Reduced);
    assert!(!card.moving() && card.side.value == 1.0);
}

#[test]
fn it_goes_with_its_button_and_asks_for_one_frame_each_time() {
    let mut card = Card::new(1, &say(Stage::Written));
    let end = RectF::new(0.0, 0.0, 9.0, 9.0);
    // Nothing to hang from yet: it asks once, though nobody draws it, and gives up in the end.
    for _ in 0..2 {
        assert!(!card.hang(None, 2, end) && card.moving());
        assert!(card.step(0.01, MotionPreference::Full) && !card.moving());
    }
    assert!(card.hang(None, 2, end) && card.from == Some(end));
    assert!(card.hang(Some(FIELD), 2, end) && !card.moving());
    // The window was made narrower, and the button is elsewhere.
    let there = RectF { x: 500.0, ..FIELD };
    card.go_with(None);
    card.go_with(Some(FIELD));
    assert!(!card.moving());
    card.go_with(Some(there));
    assert!(card.step(0.01, MotionPreference::Full) && !card.moving() && card.from == Some(there));
}

#[test]
fn what_no_longer_answers_is_let_go() {
    let mut card = Card::new(1, &say(Stage::Fetching));
    (card.hover, card.pressed, card.focus) = (Some(Part::Cancel), Some(Part::Cancel), Some(Part::Into));
    card.follow(&say(Stage::Working));
    assert_eq!((card.hover, card.pressed, card.focus), (None, None, Some(Part::Into)));
}

/// Pictures of it, for the eye. Run by hand with `MAKO_SETTINGS_SNAPSHOT_DIR` set.
#[test]
#[ignore = "writes pictures"]
fn translate_card_snapshot() {
    let Some(dir) = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let mut text = texts();
    let mut symbols = PanelMarks::default();
    let names = ["written", "get", "fetching", "working", "shown", "failed", "unfetched", "own", "unknown"];
    let mut states: Vec<(String, Say, Card)> = every("en", "pt")
        .into_iter()
        .zip(names)
        .map(|(say, name)| (name.to_string(), Say { here: if name == "fetching" { 0.43 } else { 0.0 }, missing: say.missing.map(|_| 34), ..say }))
        .map(|(name, say)| {
            let mut card = Card::new(1, &say);
            card.arc = 0.1;
            (name, say, card)
        })
        .collect();
    let mut with = |name: &str, stage: Stage, change: fn(&mut Card)| {
        let mut card = Card::new(1, &say(stage));
        change(&mut card);
        states.push((name.into(), say(stage), card));
    };
    with("hover-from", Stage::Written, |card| card.hover = Some(Part::From));
    with("hover-action", Stage::Written, |card| card.hover = Some(Part::Action));
    with("held-action", Stage::Written, |card| (card.hover, card.pressed) = (Some(Part::Action), Some(Part::Action)));
    with("focus-into", Stage::Shown, |card| card.focus = Some(Part::Into));
    with("focus-turn", Stage::Shown, |card| card.focus = Some(Part::Turn));
    with("focus-action", Stage::Written, |card| card.focus = Some(Part::Action));
    with("focus-more", Stage::Written, |card| card.focus = Some(Part::More));
    with("going", Stage::Working, |card| {
        (card.side.value, card.side.velocity, card.turn.value) = (0.45, 6.0, 0.4);
    });
    let long = Say { from: Some("no"), into: "zh_hant", ..say(Stage::Written) };
    states.push(("long".into(), long.clone(), Card::new(1, &long)));
    for (dark, s) in [(false, 1.0), (true, 1.0), (false, 1.5), (false, 2.0), (true, 2.0)] {
        let palette = super::super::glass_layer::inks(super::super::tokens(&shell_core::Appearance::default(), dark));
        for (name, say, card) in &states {
            let geom = lay(&mut text, say, s);
            let (w, h) = (geom.layer.width as usize, geom.layer.height as usize);
            let mut layer = vec![0u32; w * h];
            let mut canvas = Canvas::new(&mut layer, w, h);
            super::super::glass::panel_body(&mut canvas, geom.panel, super::super::menu_look::radii(s).0, dark, s);
            let mut pens = Pens { text: &mut text, symbols: &mut symbols, palette: &palette, glass: Default::default() };
            draw(&mut canvas, &mut pens, sonari_strings_in(Language::PtBr), say, card, &geom, s);
            let behind = if dark { 0xFF_303034u32 } else { 0xFF_DCE6E4 };
            let rgb: Vec<u8> = layer
                .iter()
                .map(|p| mako_ui::color::blend_premul_over(behind, *p))
                .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, p as u8])
                .collect();
            let file = format!("card-{name}-{}-{}.png", if dark { "dark" } else { "light" }, (s * 100.0) as i32);
            std::fs::write(dir.join(file), crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
        }
    }
}
