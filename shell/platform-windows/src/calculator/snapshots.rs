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
    AngleUnit, BinaryOp, CalcDecimal, CalcMode, CalculatorEngine, CharView, ConstKind, FnLabels,
    FormatOptions, HistoryEntry, PostfixOp, ProgBase, ProgOp, Token, WordSize,
};
use shell_core::converter::UnitCategory;
use mako_chrome::WindowChromeState;
use mako_ui::motion::{DampedSpring, MotionPreference};
use mako_ui::widgets::button::ButtonPhysics;
use mako_ui::{Canvas, TextEngine, ThemeTokens};
use shell_core::{GlassProfile, Language, ScreenRect};

use super::layered_host::{shadow_margin_px, window_frame_size_px};
use super::layout::{BasicKey, CalcHit, CalcLayout, RpnPill, SCI_KEY_W_DIP, SciKey};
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
    sci_mode_t: f32,
    prog_mode: bool,
    prog_show_binary: bool,
    convert_enabled: bool,
    rpn_enabled: bool,
    tooltip_key: Option<SciKey>,
    hovered: Option<CalcHit>,
    pressed: Option<CalcHit>,
    selected_history: Option<u64>,
    hover_key_amt: f32,
    press_key_amt: f32,
}

impl SnapshotOpts {
    fn basic(dark: bool, scale: f32, sidebar_t: f32) -> Self {
        Self {
            dark,
            scale,
            sidebar_t,
            sci_mode_t: 0.0,
            prog_mode: false,
            prog_show_binary: false,
            convert_enabled: false,
            rpn_enabled: false,
            tooltip_key: None,
            hovered: None,
            pressed: None,
            selected_history: None,
            hover_key_amt: 0.0,
            press_key_amt: 0.0,
        }
    }
}

fn render_snapshot_with_text(
    text: &mut TextEngine,
    engine: &CalculatorEngine,
    entries: &[HistoryEntry],
    opts: SnapshotOpts,
    dirty_override: Option<Vec<ScreenRect>>,
) -> (usize, usize, Vec<u32>) {
    let lang = Language::PtBr;
    let labels = FnLabels::for_language(lang);
    let display = engine.display_state(lang, true, None, &labels);
    let layout = CalcLayout::compute_all(
        opts.scale,
        opts.sidebar_t,
        opts.sci_mode_t,
        opts.prog_mode,
        opts.prog_show_binary,
        opts.convert_enabled,
        opts.rpn_enabled,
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

    let mut scene = CalcScene::default();
    let tokens = ThemeTokens::new(opts.dark);
    let mut chrome = WindowChromeState::new(CalcLayout::capabilities(false));
    chrome.on_focus_changed(true);
    let dirty = dirty_override.unwrap_or_else(|| vec![ScreenRect::new(0, 0, fw, fh)]);

    let fmt_opts = FormatOptions {
        lang,
        use_thousands: true,
        max_sig: 12,
        fixed_decimals: None,
        compact_history: false,
    };
    let (rpn_z_str, rpn_y_str) = if opts.rpn_enabled {
        let (z, y, _) = engine.rpn_view();
        (z.format(fmt_opts), y.format(fmt_opts))
    } else {
        (None, None)
    };
    let tooltip = opts.tooltip_key.and_then(|sk| {
        let rect = layout.sci_keys.iter().find(|k| k.key == sk)?.rect;
        let tip = sk.tooltip(engine.second_layer, lang)?;
        Some((rect, tip))
    });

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
        rpn_z: rpn_z_str.as_deref(),
        rpn_y: rpn_y_str.as_deref(),
        prog: opts.prog_mode.then_some(&engine.programmer),
        convert: opts.convert_enabled.then_some(&engine.convert),
        tooltip,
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
    scene.draw(&mut canvas, text, &view, &dirty, (margin, margin));
    (w, h, pixels)
}

fn render_snapshot(
    engine: &CalculatorEngine,
    entries: &[HistoryEntry],
    opts: SnapshotOpts,
    dirty_override: Option<Vec<ScreenRect>>,
) -> (usize, usize, Vec<u32>) {
    let mut text = build_compact_text_engine();
    render_snapshot_with_text(&mut text, engine, entries, opts, dirty_override)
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

    save("basic_dark_1x.png", true, render_snapshot(&eng_230, &[], SnapshotOpts::basic(true, 1.0, 0.0), None));
    save("basic_light_1x.png", false, render_snapshot(&eng_230, &[], SnapshotOpts::basic(false, 1.0, 0.0), None));
    save("basic_dark_2x.png", true, render_snapshot(&eng_230, &[], SnapshotOpts::basic(true, 2.0, 0.0), None));

    let mut eng_hover = CalculatorEngine::new();
    eng_hover.input_digit(4);
    eng_hover.input_digit(2);
    eng_hover.input_binary(BinaryOp::Add);
    save("basic_dark_hover_pressed.png", true, render_snapshot(&eng_hover, &[], SnapshotOpts {
        hovered: Some(CalcHit::Key(BasicKey::Digit(7))),
        pressed: Some(CalcHit::Key(BasicKey::Equals)),
        hover_key_amt: 1.0,
        press_key_amt: 1.0,
        ..SnapshotOpts::basic(true, 2.0, 0.0)
    }, None));

    let mut eng_30 = CalculatorEngine::new();
    for b in "123456789012345678901234567890".bytes() {
        eng_30.input_digit(b - b'0');
    }
    save("basic_dark_overflow_30digits.png", true, render_snapshot(&eng_30, &[], SnapshotOpts::basic(true, 2.0, 0.0), None));

    save("basic_dark_history_1x.png", true, render_snapshot(&eng_230, &history, SnapshotOpts {
        selected_history: Some(5),
        ..SnapshotOpts::basic(true, 1.0, 1.0)
    }, None));
    save("basic_light_history_1x.png", false, render_snapshot(&eng_230, &history, SnapshotOpts {
        selected_history: Some(5),
        ..SnapshotOpts::basic(false, 1.0, 1.0)
    }, None));
    save("basic_dark_history_2x.png", true, render_snapshot(&eng_230, &history, SnapshotOpts {
        selected_history: Some(5),
        ..SnapshotOpts::basic(true, 2.0, 1.0)
    }, None));

    // Scientific 10x5 snapshots (`final.mp4`: `π×5²=78,53981634` + `Rad` button).
    let mut eng_sci = CalculatorEngine::new();
    eng_sci.mode = CalcMode::Scientific;
    eng_sci.input_constant(ConstKind::Pi);
    eng_sci.input_binary(BinaryOp::Mul);
    eng_sci.input_digit(5);
    eng_sci.input_postfix(PostfixOp::Square);
    eng_sci.evaluate(NOW_UNIX_S - 30, Language::PtBr, true, &labels);

    save("sci_dark_2x.png", true, render_snapshot(&eng_sci, &[], SnapshotOpts {
        sci_mode_t: 1.0,
        ..SnapshotOpts::basic(true, 2.0, 0.0)
    }, None));
    save("sci_light_1x.png", false, render_snapshot(&eng_sci, &[], SnapshotOpts {
        sci_mode_t: 1.0,
        ..SnapshotOpts::basic(false, 1.0, 0.0)
    }, None));
    save("sci_dark_history_1x.png", true, render_snapshot(&eng_sci, &history, SnapshotOpts {
        sci_mode_t: 1.0,
        selected_history: Some(5),
        ..SnapshotOpts::basic(true, 1.0, 1.0)
    }, None));

    let mut eng_second = eng_sci;
    eng_second.set_second_layer(true);
    eng_second.angle_unit = AngleUnit::Rad;
    eng_second.memory_add();
    save("sci_dark_second_2x.png", true, render_snapshot(&eng_second, &[], SnapshotOpts {
        sci_mode_t: 1.0,
        hovered: Some(CalcHit::SciKey(SciKey::Log10OrLog2)),
        ..SnapshotOpts::basic(true, 2.0, 0.0)
    }, None));
    save("sci_dark_tooltip_2x.png", true, render_snapshot(&eng_second, &[], SnapshotOpts {
        sci_mode_t: 1.0,
        tooltip_key: Some(SciKey::YRoot),
        hovered: Some(CalcHit::SciKey(SciKey::YRoot)),
        ..SnapshotOpts::basic(true, 2.0, 0.0)
    }, None));

    // Basic RPN stack snapshot (`Z` / `Y` / `X` + `x↔y`, `R↓`, `Drop`, `Enter`).
    let mut eng_rpn = CalculatorEngine::new();
    eng_rpn.set_rpn_enabled(true);
    eng_rpn.input_digit(4);
    eng_rpn.input_digit(2);
    eng_rpn.rpn_enter();
    eng_rpn.input_digit(1);
    eng_rpn.input_digit(0);
    eng_rpn.rpn_enter();
    eng_rpn.input_digit(3);
    save("basic_dark_rpn_2x.png", true, render_snapshot(&eng_rpn, &[], SnapshotOpts {
        rpn_enabled: true,
        ..SnapshotOpts::basic(true, 2.0, 0.0)
    }, None));

    // Programmer 7x6 snapshots (compact, 64-bit binary panel + Unicode/ASCII, Oct disabled keys).
    let mut eng_prog = CalculatorEngine::new();
    eng_prog.mode = CalcMode::Programmer;
    eng_prog.programmer.set_base(ProgBase::Hex);
    eng_prog.programmer.set_value(0x1234_ABCD);
    save("prog_dark_2x.png", true, render_snapshot(&eng_prog, &[], SnapshotOpts {
        prog_mode: true,
        ..SnapshotOpts::basic(true, 2.0, 0.0)
    }, None));

    let mut eng_prog_bin = CalculatorEngine::new();
    eng_prog_bin.mode = CalcMode::Programmer;
    eng_prog_bin.programmer.set_base(ProgBase::Hex);
    eng_prog_bin.programmer.set_word_size(WordSize::W32);
    eng_prog_bin.programmer.char_view = CharView::Unicode;
    eng_prog_bin.programmer.show_binary = true;
    eng_prog_bin.programmer.set_value(0x03C0);
    save("prog_dark_binary_2x.png", true, render_snapshot(&eng_prog_bin, &[], SnapshotOpts {
        prog_mode: true,
        prog_show_binary: true,
        hovered: Some(CalcHit::ProgBit(7)),
        ..SnapshotOpts::basic(true, 2.0, 0.0)
    }, None));

    let mut eng_prog_light = CalculatorEngine::new();
    eng_prog_light.mode = CalcMode::Programmer;
    eng_prog_light.programmer.set_base(ProgBase::Dec);
    eng_prog_light.programmer.set_word_size(WordSize::W8);
    eng_prog_light.programmer.char_view = CharView::Ascii;
    eng_prog_light.programmer.show_binary = true;
    eng_prog_light.programmer.set_value(0x41);
    save("prog_light_binary_1x.png", false, render_snapshot(&eng_prog_light, &[], SnapshotOpts {
        prog_mode: true,
        prog_show_binary: true,
        ..SnapshotOpts::basic(false, 1.0, 0.0)
    }, None));

    let mut eng_prog_oct = CalculatorEngine::new();
    eng_prog_oct.mode = CalcMode::Programmer;
    eng_prog_oct.programmer.set_base(ProgBase::Oct);
    eng_prog_oct.programmer.set_value(0o755);
    eng_prog_oct.programmer.input_binary(ProgOp::Or);
    save("prog_dark_oct_1x.png", true, render_snapshot(&eng_prog_oct, &[], SnapshotOpts {
        prog_mode: true,
        ..SnapshotOpts::basic(true, 1.0, 0.0)
    }, None));

    // Bidirectional Convert overlay snapshots (Currency live expr, Temperature Light, Fuel Sci).
    let mut eng_conv_curr = CalculatorEngine::new();
    eng_conv_curr.convert.enabled = true;
    eng_conv_curr.convert.set_category(UnitCategory::Currency);
    for d in [1u8, 5, 0] {
        let _ = eng_conv_curr.convert.from_expr.push(Token::Digit(d));
    }
    let _ = eng_conv_curr.convert.from_expr.push(Token::Bin(BinaryOp::Add));
    for t in [Token::Digit(4), Token::Digit(9), Token::Dot, Token::Digit(9), Token::Digit(0)] {
        let _ = eng_conv_curr.convert.from_expr.push(t);
    }
    save("basic_dark_convert_2x.png", true, render_snapshot(&eng_conv_curr, &[], SnapshotOpts {
        convert_enabled: true,
        ..SnapshotOpts::basic(true, 2.0, 0.0)
    }, None));

    let mut eng_conv_temp = CalculatorEngine::new();
    eng_conv_temp.convert.enabled = true;
    eng_conv_temp.convert.set_category(UnitCategory::Temperature);
    eng_conv_temp.convert.from_expr.set_from_decimal(CalcDecimal::from_i64(30));
    save("basic_light_convert_1x.png", false, render_snapshot(&eng_conv_temp, &[], SnapshotOpts {
        convert_enabled: true,
        ..SnapshotOpts::basic(false, 1.0, 0.0)
    }, None));

    let mut eng_conv_fuel = CalculatorEngine::new();
    eng_conv_fuel.mode = CalcMode::Scientific;
    eng_conv_fuel.convert.enabled = true;
    eng_conv_fuel.convert.set_category(UnitCategory::Fuel);
    eng_conv_fuel.convert.from_expr.set_from_decimal(CalcDecimal::from_i64(20));
    save("sci_dark_convert_1x.png", true, render_snapshot(&eng_conv_fuel, &[], SnapshotOpts {
        sci_mode_t: 1.0,
        convert_enabled: true,
        ..SnapshotOpts::basic(true, 1.0, 0.0)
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
    let (fw, fh, full) = render_snapshot(&eng, &[], SnapshotOpts::basic(true, 1.0, 0.0), None);
    let sub_rect = ScreenRect::new(32, 160, 120, 120);
    let (_, _, partial) = render_snapshot(&eng, &[], SnapshotOpts::basic(true, 1.0, 0.0), Some(vec![sub_rect]));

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

#[test]
fn basic_and_scientific_never_load_mono_font() {
    let mut text = build_compact_text_engine();
    assert!(!text.mono_loaded(), "Mono must start unloaded");

    let mut eng = CalculatorEngine::new();
    eng.input_digit(4);
    eng.input_digit(2);
    let _ = render_snapshot_with_text(
        &mut text,
        &eng,
        &sample_history_entries(),
        SnapshotOpts::basic(true, 1.0, 1.0),
        None,
    );
    assert!(!text.mono_loaded(), "Basic + History must never load Mono");

    eng.mode = CalcMode::Scientific;
    eng.set_second_layer(true);
    eng.angle_unit = AngleUnit::Rad;
    let _ = render_snapshot_with_text(
        &mut text,
        &eng,
        &[],
        SnapshotOpts {
            sci_mode_t: 1.0,
            tooltip_key: Some(SciKey::YRoot),
            ..SnapshotOpts::basic(true, 1.0, 0.0)
        },
        None,
    );
    assert!(!text.mono_loaded(), "Scientific + 2nd + tooltip must never load Mono");

    eng.mode = CalcMode::Basic;
    eng.set_rpn_enabled(true);
    let _ = render_snapshot_with_text(
        &mut text,
        &eng,
        &[],
        SnapshotOpts {
            rpn_enabled: true,
            ..SnapshotOpts::basic(true, 1.0, 0.0)
        },
        None,
    );
    assert!(!text.mono_loaded(), "Basic RPN must never load Mono");

    eng.set_rpn_enabled(false);
    eng.mode = CalcMode::Programmer;
    eng.programmer.show_binary = true;
    eng.programmer.set_value(0x41);
    let _ = render_snapshot_with_text(
        &mut text,
        &eng,
        &[],
        SnapshotOpts {
            prog_mode: true,
            prog_show_binary: true,
            ..SnapshotOpts::basic(true, 1.0, 0.0)
        },
        None,
    );
    assert!(text.mono_loaded(), "Programmer mode must lazily initialize Mono");
}

#[test]
fn every_scientific_label_fits_in_all_6_languages() {
    let mut text = build_compact_text_engine();
    for scale in [1.0f32, 2.0] {
        let max_key_w = (SCI_KEY_W_DIP - 6.0) * scale;
        let max_pill_w = 42.0 * scale;
        for lang in Language::ALL {
            for second in [false, true] {
                for angle in [AngleUnit::Deg, AngleUnit::Rad] {
                    for row in &SciKey::GRID {
                        for &key in row {
                            if matches!(key, SciKey::Basic(_)) {
                                continue;
                            }
                            let lbl = key.label(second, angle, lang);
                            assert!(!lbl.is_empty(), "{key:?} empty in {lang:?}");
                            let sz = if lbl.chars().count() >= 5 {
                                (11.5 * scale).round()
                            } else if lbl.chars().count() >= 4 {
                                (12.5 * scale).round()
                            } else {
                                (14.0 * scale).round()
                            };
                            let w = text.measure_width(lbl, mako_ui::FontFace::Regular, sz);
                            assert!(
                                w <= max_key_w,
                                "label {lbl:?} ({key:?}, {lang:?}, 2nd={second}, scale={scale}) width {w:.1} > {max_key_w:.1}"
                            );
                        }
                    }
                }
            }
            for pill in RpnPill::ALL {
                let lbl = pill.label(lang);
                let w = text.measure_width(lbl, mako_ui::FontFace::Semibold, (10.5 * scale).round());
                assert!(
                    w <= max_pill_w,
                    "pill {lbl:?} ({pill:?}, {lang:?}, scale={scale}) width {w:.1} > {max_pill_w:.1}"
                );
            }
        }
    }
}
