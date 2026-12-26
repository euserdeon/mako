//! Non-intrusive snapshot renderer and invariant tests for Mako Calculator (Etapa 2).
//!
//! Run ignored snapshots to review Light, Dark, and 2× DPI renders visually:
//! ```powershell
//! $env:MAKO_CALC_SNAPSHOT_DIR = "$env:TEMP\mako-calc-snap"
//! cargo test -p platform-windows calculator_snapshot -- --ignored
//! ```

use std::path::PathBuf;
use std::time::{Duration, Instant};

use calc_core::{
    BinaryOp, CalcDecimal, CalcMode, CalculatorEngine, FnLabels, HistoryEntry, PostfixOp,
};
use mako_chrome::WindowChromeState;
use mako_ui::motion::{DampedSpring, MotionPreference};
use mako_ui::widgets::button::ButtonPhysics;
use mako_ui::{Canvas, ThemeTokens};
use shell_core::{GlassProfile, Language, ScreenRect};

use super::layered_host::{shadow_margin_px, window_frame_size_px};
use super::layout::{BasicKey, CalcHit, CalcLayout};
use super::scene::{CalcScene, CalcView};
use super::{SIDEBAR_SPRING, build_compact_text_engine};
use crate::glass_panels::render_compact_alert_cpu_bgra;
use crate::test_png::encode_png;

const NOW_UNIX_S: i64 = 1_766_736_000;

fn sample_history_entries() -> Vec<HistoryEntry> {
    vec![
        HistoryEntry {
            id: 5,
            timestamp_unix_s: NOW_UNIX_S - 60,
            expr_plain: "200+15%".into(),
            tokens: Vec::new(),
            result_exact: "230".into(),
            mode: CalcMode::Basic,
        },
        HistoryEntry {
            id: 4,
            timestamp_unix_s: NOW_UNIX_S - 120,
            expr_plain: "22÷7".into(),
            tokens: Vec::new(),
            result_exact: (CalcDecimal::from_i64(22) / CalcDecimal::from_i64(7))
                .to_exact_string(),
            mode: CalcMode::Basic,
        },
        HistoryEntry {
            id: 3,
            timestamp_unix_s: NOW_UNIX_S - 180,
            expr_plain: "8.888.888.888×77.777.777.777.777".into(),
            tokens: Vec::new(),
            result_exact: (CalcDecimal::from_i64(8_888_888_888)
                * CalcDecimal::from_i64(77_777_777_777_777))
            .to_exact_string(),
            mode: CalcMode::Basic,
        },
        HistoryEntry {
            id: 2,
            timestamp_unix_s: NOW_UNIX_S - 240,
            expr_plain: "2.739,9×3".into(),
            tokens: Vec::new(),
            result_exact: "8219.7".into(),
            mode: CalcMode::Basic,
        },
        HistoryEntry {
            id: 1,
            timestamp_unix_s: NOW_UNIX_S - 300,
            expr_plain: "2.590+149,90".into(),
            tokens: Vec::new(),
            result_exact: "2739.9".into(),
            mode: CalcMode::Basic,
        },
    ]
}

fn premul_bgra_to_rgb_on_backdrop(pixels: &[u32], w: usize, h: usize, dark: bool) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        let v = y as f32 / h.max(1) as f32;
        let (br, bg, bb) = if dark {
            // Subtle Tahoe lake-blue desktop gradient behind the floating glass shadow/sidebar.
            (
                (28.0 + 30.0 * v) as u32,
                (62.0 + 52.0 * v) as u32,
                (108.0 + 48.0 * v) as u32,
            )
        } else {
            (
                (172.0 + 44.0 * v) as u32,
                (204.0 + 30.0 * v) as u32,
                (228.0 + 18.0 * v) as u32,
            )
        };
        for x in 0..w {
            let px = pixels[y * w + x];
            let sa = (px >> 24) & 0xFF;
            let sr = (px >> 16) & 0xFF;
            let sg = (px >> 8) & 0xFF;
            let sb = px & 0xFF;
            let inv = 255 - sa;
            rgb.push((sr + br * inv / 255).min(255) as u8);
            rgb.push((sg + bg * inv / 255).min(255) as u8);
            rgb.push((sb + bb * inv / 255).min(255) as u8);
        }
    }
    rgb
}

struct SnapshotOpts {
    dark: bool,
    scale: f32,
    sidebar_t: f32,
    hovered: Option<CalcHit>,
    pressed: Option<CalcHit>,
    selected_history: Option<u64>,
    hover_key_amt: f32,
    press_key_amt: f32,
}

fn render_snapshot(
    engine: &CalculatorEngine,
    entries: &[HistoryEntry],
    opts: SnapshotOpts,
    dirty_override: Option<Vec<ScreenRect>>,
) -> (usize, usize, Vec<u32>) {
    let lang = Language::PtBr;
    let labels = FnLabels::for_language(lang);
    let display = engine.display_state(lang, true, None, &labels);
    let layout = CalcLayout::compute(
        opts.scale,
        opts.sidebar_t,
        entries,
        NOW_UNIX_S,
        0,
        0.0,
        lang,
    );
    let (fw, fh) = window_frame_size_px(layout.body_w_dip, layout.body_h_dip, opts.scale);
    let (w, h) = (fw as usize, fh as usize);
    let margin = shadow_margin_px(opts.scale);
    let mut pixels = vec![0u32; w * h];
    // Pre-fill opaque wallpaper behind sidebar glass so tidal-glass refracts a real backdrop.
    for y in 0..h {
        let v = y as f32 / h.max(1) as f32;
        let (r, g, b) = if opts.dark {
            ((28.0 + 34.0 * v) as u32, (66.0 + 50.0 * v) as u32, (112.0 + 46.0 * v) as u32)
        } else {
            ((172.0 + 42.0 * v) as u32, (206.0 + 28.0 * v) as u32, (228.0 + 18.0 * v) as u32)
        };
        let px = 0xFF00_0000 | (r << 16) | (g << 8) | b;
        pixels[y * w..(y + 1) * w].fill(px);
    }

    let mut text = build_compact_text_engine();
    let mut scene = CalcScene::default();
    let tokens = ThemeTokens::new(opts.dark);
    let mut chrome = WindowChromeState::new(CalcLayout::capabilities(false));
    chrome.on_focus_changed(true);
    let dirty = dirty_override.unwrap_or_else(|| vec![ScreenRect::new(0, 0, fw, fh)]);

    let press_fn = |k: BasicKey| {
        if opts.pressed == Some(CalcHit::Key(k)) {
            opts.press_key_amt
        } else {
            0.0
        }
    };
    let hover_fn = |k: BasicKey| {
        if opts.hovered == Some(CalcHit::Key(k)) {
            opts.hover_key_amt
        } else {
            0.0
        }
    };
    let view = CalcView {
        layout: &layout,
        tokens: &tokens,
        glass: GlassProfile::default(),
        lang,
        use_thousands: true,
        display: &display,
        clear_is_ac: engine.clear_button_is_ac(),
        pending_op: engine.pending_operator(),
        angle_unit: engine.angle_unit,
        second_layer: engine.second_layer,
        has_memory: engine.has_memory(),
        rpn_z: None,
        rpn_y: None,
        tooltip: None,
        focused_window: true,
        modal_open: false,
        hovered: opts.hovered,
        pressed: opts.pressed,
        kb_focus: None,
        chrome: &chrome,
        entries,
        selected_history: opts.selected_history,
        hover_pill_y: None,
        hover_pill_alpha: 0.0,
        selection_pill_y: None,
        display_scroll_px: 0.0,
        sidebar_luma: Some(if opts.dark { 0.25 } else { 0.78 }),
        key_press_amount: &press_fn,
        key_hover_amount: &hover_fn,
        history_scroll_px: 0.0,
    };
    let mut canvas = Canvas::new(&mut pixels, w, h);
    scene.draw(&mut canvas, &mut text, &view, &dirty, (margin, margin));
    (w, h, pixels)
}

#[test]
#[ignore = "writes PNG snapshots for visual review; pass MAKO_CALC_SNAPSHOT_DIR"]
fn calculator_snapshot() {
    let dir = std::env::var_os("MAKO_CALC_SNAPSHOT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("mako-calc-snap"));
    std::fs::create_dir_all(&dir).expect("create snapshot dir");

    let labels = FnLabels::for_language(Language::PtBr);
    let mut eng_230 = CalculatorEngine::new();
    for d in [2, 0, 0] {
        eng_230.input_digit(d);
    }
    eng_230.input_binary(BinaryOp::Add);
    eng_230.input_digit(1);
    eng_230.input_digit(5);
    eng_230.input_postfix(PostfixOp::Percent);
    eng_230.evaluate(NOW_UNIX_S - 60, Language::PtBr, true, &labels);

    let history = sample_history_entries();
    let save = |name: &str, dark: bool, (w, h, px): (usize, usize, Vec<u32>)| {
        let rgb = premul_bgra_to_rgb_on_backdrop(&px, w, h, dark);
        let png = encode_png(w as u32, h as u32, &rgb);
        std::fs::write(dir.join(name), png).expect("write png");
    };

    save("basic_dark_1x.png", true, render_snapshot(&eng_230, &[], SnapshotOpts {
        dark: true, scale: 1.0, sidebar_t: 0.0, hovered: None, pressed: None,
        selected_history: None, hover_key_amt: 0.0, press_key_amt: 0.0,
    }, None));
    save("basic_light_1x.png", false, render_snapshot(&eng_230, &[], SnapshotOpts {
        dark: false, scale: 1.0, sidebar_t: 0.0, hovered: None, pressed: None,
        selected_history: None, hover_key_amt: 0.0, press_key_amt: 0.0,
    }, None));
    save("basic_dark_2x.png", true, render_snapshot(&eng_230, &[], SnapshotOpts {
        dark: true, scale: 2.0, sidebar_t: 0.0, hovered: None, pressed: None,
        selected_history: None, hover_key_amt: 0.0, press_key_amt: 0.0,
    }, None));

    let mut eng_hover = CalculatorEngine::new();
    eng_hover.input_digit(4);
    eng_hover.input_digit(2);
    eng_hover.input_binary(BinaryOp::Add);
    save("basic_dark_hover_pressed.png", true, render_snapshot(&eng_hover, &[], SnapshotOpts {
        dark: true, scale: 2.0, sidebar_t: 0.0,
        hovered: Some(CalcHit::Key(BasicKey::Digit(7))),
        pressed: Some(CalcHit::Key(BasicKey::Equals)),
        selected_history: None, hover_key_amt: 1.0, press_key_amt: 1.0,
    }, None));

    let mut eng_30 = CalculatorEngine::new();
    for b in "123456789012345678901234567890".bytes() {
        eng_30.input_digit(b - b'0');
    }
    save("basic_dark_overflow_30digits.png", true, render_snapshot(&eng_30, &[], SnapshotOpts {
        dark: true, scale: 2.0, sidebar_t: 0.0, hovered: None, pressed: None,
        selected_history: None, hover_key_amt: 0.0, press_key_amt: 0.0,
    }, None));

    save("basic_dark_history_1x.png", true, render_snapshot(&eng_230, &history, SnapshotOpts {
        dark: true, scale: 1.0, sidebar_t: 1.0, hovered: None, pressed: None,
        selected_history: Some(5), hover_key_amt: 0.0, press_key_amt: 0.0,
    }, None));
    save("basic_light_history_1x.png", false, render_snapshot(&eng_230, &history, SnapshotOpts {
        dark: false, scale: 1.0, sidebar_t: 1.0, hovered: None, pressed: None,
        selected_history: Some(5), hover_key_amt: 0.0, press_key_amt: 0.0,
    }, None));
    save("basic_dark_history_2x.png", true, render_snapshot(&eng_230, &history, SnapshotOpts {
        dark: true, scale: 2.0, sidebar_t: 1.0, hovered: None, pressed: None,
        selected_history: Some(5), hover_key_amt: 0.0, press_key_amt: 0.0,
    }, None));

    // Render compact Liquid Glass delete confirmation alert matching `pasted-image-1.png`.
    let t = shell_core::i18n::calculator_strings_in(Language::PtBr);
    let (aw, ah, apx) = render_compact_alert_cpu_bgra(
        t.delete_one_title,
        t.delete_body,
        t.delete_confirm,
        t.cancel,
        (0xFF, 0x9F, 0x0A),
        2.0,
        true,
    );
    save("basic_dark_delete_alert.png", true, (aw, ah, apx));
}

#[test]
fn animations_settle_deterministically_for_zero_idle() {
    let mut sb = DampedSpring::new(0.0, SIDEBAR_SPRING);
    sb.set_target(1.0);
    let mut active = false;
    for _ in 0..240 {
        active = sb.step_with_motion(1.0 / 120.0, MotionPreference::Full);
        if !active {
            break;
        }
    }
    assert!(!active, "sidebar spring failed to settle within 2s");
    assert_eq!(sb.value, 1.0);

    // Reduced motion snaps on the first step (`changed == true`) and settles immediately after.
    sb.set_target(0.0);
    assert!(sb.step_with_motion(1.0 / 120.0, MotionPreference::Reduced));
    assert_eq!(sb.value, 0.0);
    assert!(!sb.step_with_motion(1.0 / 120.0, MotionPreference::Reduced));

    // Button press/kick settles cleanly.
    let mut buttons = ButtonPhysics::default();
    let t0 = Instant::now();
    buttons.kick(BasicKey::Digit(5));
    let mut moving = true;
    for i in 1..=240 {
        moving = buttons.step(t0 + Duration::from_millis(i * 8));
        if !moving {
            break;
        }
    }
    assert!(!moving, "button physics failed to settle within ~1.9s");
}

#[test]
fn dirty_rect_matches_full_frame_pixel_for_pixel() {
    let mut eng = CalculatorEngine::new();
    eng.input_digit(7);
    let (fw, fh, full) = render_snapshot(&eng, &[], SnapshotOpts {
        dark: true, scale: 1.0, sidebar_t: 0.0, hovered: None, pressed: None,
        selected_history: None, hover_key_amt: 0.0, press_key_amt: 0.0,
    }, None);
    let sub_rect = ScreenRect::new(32, 160, 120, 120);
    let (_, _, partial) = render_snapshot(&eng, &[], SnapshotOpts {
        dark: true, scale: 1.0, sidebar_t: 0.0, hovered: None, pressed: None,
        selected_history: None, hover_key_amt: 0.0, press_key_amt: 0.0,
    }, Some(vec![sub_rect]));

    for y in sub_rect.y..sub_rect.bottom().min(fh as i32) {
        for x in sub_rect.x..sub_rect.right().min(fw as i32) {
            let idx = y as usize * fw + x as usize;
            assert_eq!(full[idx], partial[idx], "mismatch at ({x}, {y})");
        }
    }
}

#[test]
fn compact_text_engine_keeps_zero_emoji_cache_and_lazy_mono() {
    let mut text = build_compact_text_engine();
    let _ = text.measure_width("1234567890", mako_ui::FontFace::Regular, 48.0);
    let (ascii_n, glyph_n, cluster_n) = text.cache_counts();
    assert!(ascii_n <= 12, "ascii tables exceeded compact cap: {ascii_n}");
    assert!(glyph_n <= 256, "glyph cache exceeded compact cap: {glyph_n}");
    assert_eq!(cluster_n, 0, "calculator must never populate cluster/emoji cache");
}
