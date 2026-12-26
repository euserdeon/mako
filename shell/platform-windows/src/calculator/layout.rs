//! DIP-space geometry, pixel snapping, hit-testing, header relocation, and Tab order
//! for Mako Calculator (Basic 4×5 + floating History sidebar).

use calc_core::{AngleUnit, BinaryOp, HistoryBucket, HistoryEntry, ProgBase, ProgOp};
use mako_chrome::{TrafficLightMetrics, TrafficLightSide, TrafficLightsLayout, WindowCapabilities};
use mako_ui::geom::{RectF, snap_rect};
use shell_core::Language;
use shell_core::i18n::calculator_strings_in;

/// Outer body width of the Basic calculator (DIPs): `12 + 4×46 + 3×8 + 12 = 232`.
pub(crate) const BASIC_WIDTH_DIP: f32 = 232.0;
/// Outer body height of the Basic calculator (DIPs).
pub(crate) const BASIC_HEIGHT_DIP: f32 = 378.0;
/// Outer body width of the Scientific 10×5 calculator (DIPs): `12 + 10×50 + 9×7 + 5 + 12 = 592`.
pub(crate) const SCI_WIDTH_DIP: f32 = 592.0;
/// Outer body width of the Programmer 7×6 calculator (DIPs).
pub(crate) const PROG_WIDTH_DIP: f32 = 516.0;
/// Outer body height of the Programmer 7×6 calculator without binary panel (DIPs).
pub(crate) const PROG_HEIGHT_DIP: f32 = 456.0;
/// Extra height added when the 64-bit interactive binary panel is visible (DIPs).
pub(crate) const PROG_BINARY_EXTRA_H_DIP: f32 = 70.0;
/// Programmer capsule key width (DIPs).
pub(crate) const PROG_KEY_W_DIP: f32 = 58.0;
/// Programmer capsule key height (DIPs).
pub(crate) const PROG_KEY_H_DIP: f32 = 36.0;
/// Horizontal/vertical gap between adjacent Programmer keys (DIPs).
pub(crate) const PROG_KEY_GAP_DIP: f32 = 7.0;
/// Extra visual gap between bitwise | hex+digits | shift+operators groups (DIPs).
pub(crate) const PROG_GROUP_GAP_DIP: f32 = 16.0;
/// Full capsule corner radius for Programmer keys (DIPs).
pub(crate) const PROG_KEY_RADIUS_DIP: f32 = 18.0;
/// Height of the 64-bit interactive binary grid panel (DIPs).
pub(crate) const PROG_BINARY_PANEL_H_DIP: f32 = 64.0;
/// Scientific capsule key width (DIPs).
pub(crate) const SCI_KEY_W_DIP: f32 = 50.0;
/// Scientific capsule key height (DIPs).
pub(crate) const SCI_KEY_H_DIP: f32 = 44.0;
/// Gap between adjacent Scientific keys (DIPs).
pub(crate) const SCI_KEY_GAP_DIP: f32 = 7.0;
/// Extra visual gap separating cols 0–5 (scientific) and cols 6–9 (basic) (DIPs).
pub(crate) const SCI_GROUP_GAP_DIP: f32 = 5.0;
/// Full capsule corner radius for Scientific keys (DIPs).
pub(crate) const SCI_KEY_RADIUS_DIP: f32 = 22.0;
/// Extra window height added when RPN stack mode (`Z / Y / X` + 3 pills) is active (DIPs).
pub(crate) const RPN_EXTRA_H_DIP: f32 = 46.0;
/// Extra window height added when the bidirectional Convert overlay is active (DIPs).
pub(crate) const CONVERT_EXTRA_H_DIP: f32 = 58.0;
/// Horizontal padding around the keypad and display (DIPs).
pub(crate) const PAD_DIP: f32 = 12.0;
/// Basic circular key diameter (DIPs).
pub(crate) const BASIC_KEY_SIZE_DIP: f32 = 46.0;
/// Gap between adjacent Basic keys (DIPs).
pub(crate) const BASIC_KEY_GAP_DIP: f32 = 8.0;
/// Circular button radius (DIPs).
pub(crate) const BASIC_KEY_RADIUS_DIP: f32 = 23.0;
/// Width of the floating History sidebar pane (DIPs).
pub(crate) const SIDEBAR_WIDTH_DIP: f32 = 220.0;
/// Inset between the window outer edge and the floating History sidebar card (DIPs).
pub(crate) const SIDEBAR_INSET_DIP: f32 = 8.0;
/// Extra window width contributed by the open History sidebar (`220 + 8 = 228 DIP`).
pub(crate) const SIDEBAR_SPAN_DIP: f32 = SIDEBAR_WIDTH_DIP + SIDEBAR_INSET_DIP;
/// Concentric corner radius of the floating History sidebar (`26 - 8 = 18 DIP`).
pub(crate) const SIDEBAR_RADIUS_DIP: f32 = 18.0;
/// Circular header glass button size (DIPs).
pub(crate) const HEADER_BTN_SIZE_DIP: f32 = 30.0;
/// Height of one History bucket header row (DIPs).
pub(crate) const HISTORY_HEADER_H_DIP: f32 = 24.0;
/// Height of one History entry row (DIPs).
pub(crate) const HISTORY_ROW_H_DIP: f32 = 48.0;
/// Horizontal fade width applied on the left edge of an overflowing display (DIPs).
pub(crate) const DISPLAY_FADE_DIP: f32 = 24.0;
/// Threshold of `sidebar_t` during expand/collapse where the compact overflow `>>` glyph shows.
const OVERFLOW_VISIBLE_THRESHOLD: f32 = 0.08;
const OVERFLOW_MAX_THRESHOLD: f32 = 0.42;

/// Visual role of a key in the Basic 4×5 or Scientific 10×5 grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyRole {
    Utility,
    Digit,
    Operator,
    Scientific,
}

/// Compact RPN stack manipulation pills rendered above the keypad when RPN is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum RpnPill {
    SwapXY,
    RollDown,
    Drop,
}

impl RpnPill {
    pub(crate) const ALL: [Self; 3] = [Self::SwapXY, Self::RollDown, Self::Drop];

    pub(crate) fn label(self, lang: Language) -> &'static str {
        match self {
            Self::SwapXY => "x↔y",
            Self::RollDown => "R↓",
            Self::Drop => calculator_strings_in(lang).rpn_drop,
        }
    }
}

/// Logical key identity covering every cell in the Scientific 10×5 grid (`final.mp4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum SciKey {
    LParen,
    RParen,
    MemClear,
    MemAdd,
    MemSub,
    MemRecall,
    Second,
    Square,
    Cube,
    Pow,
    ExpOrPowY,
    Pow10OrPow2,
    Reciprocal,
    Sqrt,
    Cbrt,
    YRoot,
    LnOrLogY,
    Log10OrLog2,
    Factorial,
    Sin,
    Cos,
    Tan,
    ConstE,
    Ee,
    Rand,
    Sinh,
    Cosh,
    Tanh,
    ConstPi,
    AngleToggle,
    Basic(BasicKey),
}

impl SciKey {
    pub(crate) const fn role(self) -> KeyRole {
        match self {
            Self::Basic(b) => b.role(),
            _ => KeyRole::Scientific,
        }
    }

    /// Returns the localized display label matching `final.mp4` (`sen`/`sin`, `tg`/`tan`, `2nd`).
    pub(crate) fn label(self, second: bool, angle: AngleUnit, lang: Language) -> &'static str {
        let t = calculator_strings_in(lang);
        match self {
            Self::LParen => "(",
            Self::RParen => ")",
            Self::MemClear => "mc",
            Self::MemAdd => "m+",
            Self::MemSub => "m-",
            Self::MemRecall => "mr",
            Self::Second => "2nd",
            Self::Square => "x²",
            Self::Cube => "x³",
            Self::Pow => "xʸ",
            Self::ExpOrPowY => if second { "yˣ" } else { "eˣ" },
            Self::Pow10OrPow2 => if second { "2ˣ" } else { "10ˣ" },
            Self::Reciprocal => "¹/x",
            Self::Sqrt => "²√x",
            Self::Cbrt => "³√x",
            Self::YRoot => "ʸ√x",
            Self::LnOrLogY => if second { "logy" } else { "ln" },
            Self::Log10OrLog2 => if second { "log₂" } else { "log₁₀" },
            Self::Factorial => "x!",
            Self::Sin => if second { t.fn_asin } else { t.fn_sin },
            Self::Cos => if second { t.fn_acos } else { t.fn_cos },
            Self::Tan => if second { t.fn_atan } else { t.fn_tan },
            Self::ConstE => "e",
            Self::Ee => "EE",
            Self::Rand => t.label_rand,
            Self::Sinh => if second { t.fn_asinh } else { t.fn_sinh },
            Self::Cosh => if second { t.fn_acosh } else { t.fn_cosh },
            Self::Tanh => if second { t.fn_atanh } else { t.fn_tanh },
            Self::ConstPi => "π",
            Self::AngleToggle => match angle {
                AngleUnit::Deg => t.label_rad,
                AngleUnit::Rad => t.label_deg,
            },
            Self::Basic(_) => "",
        }
    }

    /// Returns the localized tooltip description for Scientific keys (shown after 450 ms hover).
    pub(crate) fn tooltip(self, second: bool, lang: Language) -> Option<&'static str> {
        let t = calculator_strings_in(lang);
        match self {
            Self::MemClear => Some(t.tip_mc),
            Self::MemAdd => Some(t.tip_m_plus),
            Self::MemSub => Some(t.tip_m_minus),
            Self::MemRecall => Some(t.tip_mr),
            Self::Second => Some(t.tip_second),
            Self::Square => Some(t.tip_square),
            Self::Cube => Some(t.tip_cube),
            Self::Pow => Some(t.tip_pow),
            Self::ExpOrPowY => Some(if second { t.tip_pow } else { t.tip_exp }),
            Self::Pow10OrPow2 => Some(if second { t.tip_pow2 } else { t.tip_pow10 }),
            Self::Reciprocal => Some(t.tip_reciprocal),
            Self::Sqrt => Some(t.tip_sqrt),
            Self::Cbrt => Some(t.tip_cbrt),
            Self::YRoot => Some(t.tip_yroot),
            Self::LnOrLogY => Some(if second { t.tip_log_y } else { t.tip_ln }),
            Self::Log10OrLog2 => Some(if second { t.tip_log2 } else { t.tip_log10 }),
            Self::Factorial => Some(t.tip_factorial),
            Self::Ee => Some(t.tip_ee),
            Self::Rand => Some(t.tip_rand),
            Self::AngleToggle => Some(t.tip_angle),
            _ => None,
        }
    }

    pub(crate) const GRID: [[Self; 10]; 5] = [
        [
            Self::LParen, Self::RParen, Self::MemClear, Self::MemAdd, Self::MemSub,
            Self::MemRecall, Self::Basic(BasicKey::Backspace), Self::Basic(BasicKey::Clear),
            Self::Basic(BasicKey::Percent), Self::Basic(BasicKey::Divide),
        ],
        [
            Self::Second, Self::Square, Self::Cube, Self::Pow, Self::ExpOrPowY,
            Self::Pow10OrPow2, Self::Basic(BasicKey::Digit(7)), Self::Basic(BasicKey::Digit(8)),
            Self::Basic(BasicKey::Digit(9)), Self::Basic(BasicKey::Multiply),
        ],
        [
            Self::Reciprocal, Self::Sqrt, Self::Cbrt, Self::YRoot, Self::LnOrLogY,
            Self::Log10OrLog2, Self::Basic(BasicKey::Digit(4)), Self::Basic(BasicKey::Digit(5)),
            Self::Basic(BasicKey::Digit(6)), Self::Basic(BasicKey::Subtract),
        ],
        [
            Self::Factorial, Self::Sin, Self::Cos, Self::Tan, Self::ConstE,
            Self::Ee, Self::Basic(BasicKey::Digit(1)), Self::Basic(BasicKey::Digit(2)),
            Self::Basic(BasicKey::Digit(3)), Self::Basic(BasicKey::Add),
        ],
        [
            Self::Rand, Self::Sinh, Self::Cosh, Self::Tanh, Self::ConstPi,
            Self::AngleToggle, Self::Basic(BasicKey::Negate), Self::Basic(BasicKey::Digit(0)),
            Self::Basic(BasicKey::Decimal), Self::Basic(BasicKey::Equals),
        ],
    ];
}

/// Logical key identity in the Basic 4×5 grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum BasicKey {
    Backspace,
    Clear,
    Percent,
    Divide,
    Digit(u8),
    Multiply,
    Subtract,
    Add,
    Negate,
    Decimal,
    Equals,
}

impl BasicKey {
    #[allow(dead_code)]
    pub(crate) const fn role(self) -> KeyRole {
        match self {
            Self::Backspace | Self::Clear | Self::Percent => KeyRole::Utility,
            Self::Divide | Self::Multiply | Self::Subtract | Self::Add | Self::Equals => {
                KeyRole::Operator
            }
            Self::Digit(_) | Self::Negate | Self::Decimal => KeyRole::Digit,
        }
    }

    pub(crate) const fn binary_op(self) -> Option<BinaryOp> {
        match self {
            Self::Divide => Some(BinaryOp::Div),
            Self::Multiply => Some(BinaryOp::Mul),
            Self::Subtract => Some(BinaryOp::Sub),
            Self::Add => Some(BinaryOp::Add),
            _ => None,
        }
    }

    /// Exact 4×5 Basic keypad layout (row-major, matching `final 1.mp4`).
    pub(crate) const GRID: [[Self; 4]; 5] = [
        [Self::Backspace, Self::Clear, Self::Percent, Self::Divide],
        [Self::Digit(7), Self::Digit(8), Self::Digit(9), Self::Multiply],
        [Self::Digit(4), Self::Digit(5), Self::Digit(6), Self::Subtract],
        [Self::Digit(1), Self::Digit(2), Self::Digit(3), Self::Add],
        [Self::Negate, Self::Digit(0), Self::Decimal, Self::Equals],
    ];
}

/// Compact control toggles inside the Programmer toolbar strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ProgToggle {
    Not,
    Negate,
    WordSize,
    Signed,
    CharView,
    BinaryPanel,
}

/// Logical key identity covering every cell in the Programmer 7×6 grid (`mako-calculator-spec.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ProgKey {
    Op(ProgOp),
    Digit(u8),
    Backspace,
    Clear,
    LParen,
    RParen,
    ShiftLeft1,
    ShiftRight1,
    RotateLeft,
    RotateRight,
    TwosComp,
    OnesComp,
    ByteFlip,
    WordFlip,
    AppendFF,
    Append00,
    Equals,
}

impl ProgKey {
    pub(crate) const fn role(self) -> KeyRole {
        match self {
            Self::Digit(_) => KeyRole::Digit,
            Self::Backspace | Self::Clear | Self::LParen | Self::RParen => KeyRole::Utility,
            Self::Op(ProgOp::Div | ProgOp::Mul | ProgOp::Sub | ProgOp::Add | ProgOp::Mod)
            | Self::Equals => KeyRole::Operator,
            _ => KeyRole::Scientific,
        }
    }

    pub(crate) const fn is_enabled(self, base: ProgBase) -> bool {
        match self {
            Self::Digit(d) => (d as u64) < calc_core::ProgrammerState::radix(base),
            _ => true,
        }
    }

    pub(crate) fn label(self, clear_is_ac: bool, lang: Language) -> &'static str {
        let t = calculator_strings_in(lang);
        match self {
            Self::Op(op) => op.symbol(),
            Self::Digit(d) => match d {
                0 => "0",
                1 => "1",
                2 => "2",
                3 => "3",
                4 => "4",
                5 => "5",
                6 => "6",
                7 => "7",
                8 => "8",
                9 => "9",
                10 => "A",
                11 => "B",
                12 => "C",
                13 => "D",
                14 => "E",
                _ => "F",
            },
            Self::Backspace => "⌫",
            Self::Clear => if clear_is_ac { "AC" } else { "C" },
            Self::LParen => "(",
            Self::RParen => ")",
            Self::ShiftLeft1 => "<<",
            Self::ShiftRight1 => ">>",
            Self::RotateLeft => "RoL",
            Self::RotateRight => "RoR",
            Self::TwosComp => "2's",
            Self::OnesComp => "1's",
            Self::ByteFlip => t.prog_byte_flip,
            Self::WordFlip => t.prog_word_flip,
            Self::AppendFF => "FF",
            Self::Append00 => "00",
            Self::Equals => "=",
        }
    }

    pub(crate) const GRID: [[Self; 7]; 6] = [
        [
            Self::Op(ProgOp::And), Self::Op(ProgOp::Or), Self::Backspace, Self::Clear,
            Self::LParen, Self::RParen, Self::Op(ProgOp::Div),
        ],
        [
            Self::Op(ProgOp::Nor), Self::Op(ProgOp::Xor), Self::Digit(0xD), Self::Digit(0xE),
            Self::Digit(0xF), Self::ShiftLeft1, Self::Op(ProgOp::Mul),
        ],
        [
            Self::RotateLeft, Self::RotateRight, Self::Digit(0xA), Self::Digit(0xB),
            Self::Digit(0xC), Self::ShiftRight1, Self::Op(ProgOp::Sub),
        ],
        [
            Self::TwosComp, Self::OnesComp, Self::Digit(7), Self::Digit(8),
            Self::Digit(9), Self::Op(ProgOp::ShiftLeft), Self::Op(ProgOp::Add),
        ],
        [
            Self::ByteFlip, Self::WordFlip, Self::Digit(4), Self::Digit(5),
            Self::Digit(6), Self::Op(ProgOp::ShiftRight), Self::Op(ProgOp::Mod),
        ],
        [
            Self::AppendFF, Self::Append00, Self::Digit(1), Self::Digit(2),
            Self::Digit(3), Self::Digit(0), Self::Equals,
        ],
    ];
}

/// Geometry belonging strictly to the Programmer mode (`516×456` / `516×526` DIP).
#[derive(Debug, Clone)]
pub(crate) struct ProgLayout {
    pub(crate) base_rows: [(ProgBase, RectF); 4],
    pub(crate) toggles: [(ProgToggle, RectF); 6],
    pub(crate) char_badge_rect: RectF,
    pub(crate) binary_panel: Option<RectF>,
    /// Bit rects ordered from MSB (`63`) down to LSB (`0`).
    pub(crate) bits: Vec<(u8, RectF)>,
    pub(crate) keys: Vec<(ProgKey, RectF, f32)>,
}

/// Geometry for the dual-display bidirectional Convert overlay (`+58 DIP` height).
#[derive(Debug, Clone, Copy)]
pub(crate) struct ConvertLayout {
    pub(crate) category_btn: RectF,
    pub(crate) status_rect: RectF,
    pub(crate) from_card: RectF,
    pub(crate) from_unit_btn: RectF,
    pub(crate) from_value_rect: RectF,
    pub(crate) to_card: RectF,
    pub(crate) to_unit_btn: RectF,
    pub(crate) to_value_rect: RectF,
    pub(crate) swap_btn: RectF,
}

/// Every interactive target in the Basic, Scientific, Programmer, Convert, and History views.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum CalcHit {
    Close,
    Minimize,
    Maximize,
    SidebarToggle,
    Trash,
    Overflow,
    ModeButton,
    Key(BasicKey),
    SciKey(SciKey),
    RpnPill(RpnPill),
    ProgKey(ProgKey),
    ProgBase(ProgBase),
    ProgToggle(ProgToggle),
    ProgBit(u8),
    ConvertCategory,
    ConvertFromField,
    ConvertFromUnit,
    ConvertToField,
    ConvertToUnit,
    ConvertSwap,
    Display,
    HistoryRow(u64),
}

/// One placed Scientific capsule button in physical body-local pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SciKeyRect {
    pub(crate) key: SciKey,
    pub(crate) rect: RectF,
    pub(crate) radius: f32,
}

/// One placed keypad button in physical body-local pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct KeyRect {
    pub(crate) key: BasicKey,
    pub(crate) rect: RectF,
    pub(crate) radius: f32,
}

/// One visible item inside the floating History sidebar list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum HistoryItemLayout {
    Header {
        bucket: HistoryBucket,
        year: i32,
        month: u8,
        rect: RectF,
        divider_before: bool,
    },
    Entry {
        id: u64,
        rect: RectF,
    },
}

/// Complete computed geometry for one frame (physical pixels, origin = top-left of body).
#[derive(Debug, Clone)]
pub(crate) struct CalcLayout {
    pub(crate) scale: f32,
    pub(crate) body_w_dip: f32,
    pub(crate) body_h_dip: f32,
    pub(crate) body_rect: RectF,
    pub(crate) sidebar_card: Option<RectF>,
    pub(crate) sidebar_list_rect: Option<RectF>,
    pub(crate) history_items: Vec<HistoryItemLayout>,
    pub(crate) history_content_h: f32,
    pub(crate) history_max_scroll: f32,
    pub(crate) traffic_lights: TrafficLightsLayout,
    pub(crate) sidebar_btn: RectF,
    pub(crate) trash_btn: Option<RectF>,
    pub(crate) overflow_btn: Option<RectF>,
    pub(crate) mode_btn: RectF,
    pub(crate) secondary_display: RectF,
    pub(crate) primary_display: RectF,
    pub(crate) angle_badge_rect: Option<RectF>,
    pub(crate) rpn_z_rect: Option<RectF>,
    pub(crate) rpn_y_rect: Option<RectF>,
    pub(crate) rpn_pills: Vec<(RpnPill, RectF)>,
    pub(crate) keys: [KeyRect; 20],
    pub(crate) sci_keys: Vec<SciKeyRect>,
    pub(crate) prog: Option<ProgLayout>,
    pub(crate) convert: Option<ConvertLayout>,
    pub(crate) rpn_enabled: bool,
}

impl CalcLayout {
    /// Builds snapped geometry for Basic mode (`sci_mode_t = 0.0`, `rpn_enabled = false`).
    #[cfg(test)]
    pub(crate) fn compute(
        scale: f32,
        sidebar_t: f32,
        entries: &[HistoryEntry],
        now_unix_s: i64,
        utc_offset_secs: i32,
        history_scroll_px: f32,
        lang: Language,
    ) -> Self {
        Self::compute_all(
            scale,
            sidebar_t,
            0.0,
            false,
            false,
            false,
            false,
            entries,
            now_unix_s,
            utc_offset_secs,
            history_scroll_px,
            lang,
        )
    }

    /// Builds snapped geometry supporting continuous Basic ↔ Scientific morph (`sci_mode_t`)
    /// and the optional `+46 DIP` RPN stack overlay (`Z / Y / X` + 3 pills).
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn compute_mode(
        scale: f32,
        sidebar_t: f32,
        sci_mode_t: f32,
        rpn_enabled: bool,
        entries: &[HistoryEntry],
        now_unix_s: i64,
        utc_offset_secs: i32,
        history_scroll_px: f32,
        lang: Language,
    ) -> Self {
        Self::compute_all(
            scale,
            sidebar_t,
            sci_mode_t,
            false,
            false,
            false,
            rpn_enabled,
            entries,
            now_unix_s,
            utc_offset_secs,
            history_scroll_px,
            lang,
        )
    }

    /// Full layout builder covering Basic, Scientific, Programmer (with optional 64-bit binary
    /// grid), Convert dual-display overlay, RPN stack, and floating History sidebar.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn compute_all(
        scale: f32,
        sidebar_t: f32,
        sci_mode_t: f32,
        prog_mode: bool,
        prog_show_binary: bool,
        convert_enabled: bool,
        rpn_enabled: bool,
        entries: &[HistoryEntry],
        now_unix_s: i64,
        utc_offset_secs: i32,
        history_scroll_px: f32,
        lang: Language,
    ) -> Self {
        let _ = lang;
        let t = sidebar_t.clamp(0.0, 1.0);
        let mt = sci_mode_t.clamp(0.0, 1.0);
        let conv_on = convert_enabled && !prog_mode;
        let pane_w_dip = if prog_mode {
            PROG_WIDTH_DIP
        } else {
            BASIC_WIDTH_DIP + (SCI_WIDTH_DIP - BASIC_WIDTH_DIP) * mt
        };
        let body_w_dip = pane_w_dip + SIDEBAR_SPAN_DIP * t;
        let rpn_extra = if !prog_mode && !conv_on && rpn_enabled { RPN_EXTRA_H_DIP } else { 0.0 };
        let conv_extra = if conv_on { CONVERT_EXTRA_H_DIP } else { 0.0 };
        let body_h_dip = if prog_mode {
            PROG_HEIGHT_DIP + if prog_show_binary { PROG_BINARY_EXTRA_H_DIP } else { 0.0 }
        } else {
            BASIC_HEIGHT_DIP + rpn_extra + conv_extra
        };
        let bw = (body_w_dip * scale).round();
        let bh = (body_h_dip * scale).round();
        let body_rect = RectF::new(0.0, 0.0, bw, bh);

        let main_x_dip = SIDEBAR_SPAN_DIP * t;
        let main_origin_x = (main_x_dip * scale).round();

        let show_sidebar = t > 0.001;
        let sidebar_card = show_sidebar.then(|| {
            let vis_w = (SIDEBAR_WIDTH_DIP * t).max(1.0);
            snap_rect(RectF::new(
                SIDEBAR_INSET_DIP * scale,
                SIDEBAR_INSET_DIP * scale,
                vis_w * scale,
                (body_h_dip - SIDEBAR_INSET_DIP * 2.0) * scale,
            ))
        });

        // Traffic lights & header controls relocate into the sidebar once it opens (`pasted-image-1.png`).
        let metrics = TrafficLightMetrics::MACOS_STANDARD;
        // Origin is top-left of the 12 DIP orb (centered vertically at y=22 closed, y=26 open).
        let lights_origin = if t >= 0.5 {
            (
                (SIDEBAR_INSET_DIP + 12.0) * scale,
                (SIDEBAR_INSET_DIP + 12.0) * scale,
            )
        } else {
            (12.0 * scale, 16.0 * scale)
        };
        let traffic_lights = TrafficLightsLayout::compute_at(
            lights_origin.0,
            lights_origin.1,
            scale,
            metrics,
            TrafficLightSide::Left,
        );

        let btn_px = (HEADER_BTN_SIZE_DIP * scale).round();
        let (sidebar_btn, trash_btn, overflow_btn) = if t >= 0.5 {
            let card_r = (SIDEBAR_INSET_DIP + SIDEBAR_WIDTH_DIP) * scale;
            let btn_y = ((SIDEBAR_INSET_DIP + 3.0) * scale).round();
            let sb = snap_rect(RectF::new(card_r - 8.0 * scale - btn_px, btn_y, btn_px, btn_px));
            let tr = snap_rect(RectF::new(sb.x - 6.0 * scale - btn_px, btn_y, btn_px, btn_px));
            (sb, Some(tr), None)
        } else {
            let btn_y = (7.0 * scale).round();
            let sb_x = (78.0 * scale).round();
            let sb = snap_rect(RectF::new(sb_x, btn_y, btn_px, btn_px));
            let ov = (t > OVERFLOW_VISIBLE_THRESHOLD && t < OVERFLOW_MAX_THRESHOLD).then(|| {
                snap_rect(RectF::new(sb.right() + 6.0 * scale, btn_y, btn_px, btn_px))
            });
            (sb, None, ov)
        };

        let mode_btn = snap_rect(RectF::new(
            bw - (PAD_DIP + HEADER_BTN_SIZE_DIP) * scale,
            (7.0 * scale).round(),
            btn_px,
            btn_px,
        ));

        // Display band inside the active Basic / Scientific pane (shifted for RPN when enabled).
        let disp_x = main_origin_x + (16.0 * scale).round();
        let disp_w = ((pane_w_dip - 32.0) * scale).round().max(1.0);
        let (rpn_z_rect, rpn_y_rect, sec_y_dip, prim_y_dip, rpn_pills) = if prog_mode || conv_on {
            (None, None, 38.0, 54.0, Vec::new())
        } else if rpn_enabled {
            let z_r = snap_rect(RectF::new(disp_x, (40.0 * scale).round(), disp_w, (14.0 * scale).round()));
            let y_r = snap_rect(RectF::new(disp_x, (54.0 * scale).round(), disp_w, (16.0 * scale).round()));
            let pill_y = ((body_h_dip - PAD_DIP - (5.0 * if mt >= 0.5 { SCI_KEY_H_DIP } else { BASIC_KEY_SIZE_DIP } + 4.0 * if mt >= 0.5 { SCI_KEY_GAP_DIP } else { BASIC_KEY_GAP_DIP }) - 26.0) * scale).round();
            let pill_h = (20.0 * scale).round();
            let pill_w = (46.0 * scale).round();
            let pill_gap = (6.0 * scale).round();
            let start_px = disp_x;
            let pills = RpnPill::ALL
                .iter()
                .enumerate()
                .map(|(i, &pill)| {
                    (
                        pill,
                        snap_rect(RectF::new(
                            start_px + i as f32 * (pill_w + pill_gap),
                            pill_y,
                            pill_w,
                            pill_h,
                        )),
                    )
                })
                .collect();
            (Some(z_r), Some(y_r), 54.0, 72.0, pills)
        } else {
            (None, None, 40.0, 58.0, Vec::new())
        };
        let secondary_display = snap_rect(RectF::new(
            disp_x,
            (sec_y_dip * scale).round(),
            disp_w,
            (18.0 * scale).round(),
        ));
        let primary_display = snap_rect(RectF::new(
            disp_x,
            (prim_y_dip * scale).round(),
            disp_w,
            (42.0 * scale).round(),
        ));
        let angle_badge_rect = (!prog_mode && mt >= 0.5).then(|| {
            let y_px = if conv_on {
                (154.0 * scale).round()
            } else {
                (primary_display.bottom() - 16.0 * scale).round()
            };
            snap_rect(RectF::new(
                disp_x,
                y_px,
                (38.0 * scale).round(),
                (16.0 * scale).round(),
            ))
        });

        let convert = conv_on.then(|| {
            let card_x = (main_x_dip + PAD_DIP) * scale;
            let card_w = (pane_w_dip - PAD_DIP * 2.0) * scale;
            let cat_w = (pane_w_dip - PAD_DIP * 2.0 - 44.0).clamp(88.0, 148.0);
            let category_btn = snap_rect(RectF::new(
                card_x,
                (39.0 * scale).round(),
                (cat_w * scale).round(),
                (16.0 * scale).round(),
            ));
            let status_rect = snap_rect(RectF::new(
                category_btn.right() + 6.0 * scale,
                (39.0 * scale).round(),
                (card_x + card_w - (category_btn.right() + 6.0 * scale)).max(1.0),
                (16.0 * scale).round(),
            ));
            let from_card = snap_rect(RectF::new(card_x, (58.0 * scale).round(), card_w, (42.0 * scale).round()));
            let unit_w = (76.0 * scale).round();
            let from_unit_btn = snap_rect(RectF::new(
                from_card.x + 6.0 * scale,
                from_card.y + 5.0 * scale,
                unit_w,
                (26.0 * scale).round(),
            ));
            let from_value_rect = snap_rect(RectF::new(
                from_unit_btn.right() + 6.0 * scale,
                from_card.y + 2.0 * scale,
                (from_card.right() - 8.0 * scale - (from_unit_btn.right() + 6.0 * scale)).max(1.0),
                from_card.height - 4.0 * scale,
            ));

            let to_card = snap_rect(RectF::new(card_x, (108.0 * scale).round(), card_w, (42.0 * scale).round()));
            let to_unit_btn = snap_rect(RectF::new(
                to_card.x + 6.0 * scale,
                to_card.y + 11.0 * scale,
                unit_w,
                (26.0 * scale).round(),
            ));
            let to_value_rect = snap_rect(RectF::new(
                to_unit_btn.right() + 6.0 * scale,
                to_card.y + 2.0 * scale,
                (to_card.right() - 8.0 * scale - (to_unit_btn.right() + 6.0 * scale)).max(1.0),
                to_card.height - 4.0 * scale,
            ));

            let swap_btn = snap_rect(RectF::new(
                from_unit_btn.center_x() - (12.0 * scale).round(),
                (94.0 * scale).round(),
                (24.0 * scale).round(),
                (20.0 * scale).round(),
            ));
            ConvertLayout {
                category_btn,
                status_rect,
                from_card,
                from_unit_btn,
                from_value_rect,
                to_card,
                to_unit_btn,
                to_value_rect,
                swap_btn,
            }
        });

        // 4×5 Basic circular grid.
        let basic_keypad_top_dip = body_h_dip - PAD_DIP - (5.0 * BASIC_KEY_SIZE_DIP + 4.0 * BASIC_KEY_GAP_DIP);
        let mut keys = Vec::with_capacity(20);
        for (r, row) in BasicKey::GRID.iter().enumerate() {
            for (c, &key) in row.iter().enumerate() {
                let x_dip = main_x_dip + PAD_DIP + c as f32 * (BASIC_KEY_SIZE_DIP + BASIC_KEY_GAP_DIP);
                let y_dip = basic_keypad_top_dip + r as f32 * (BASIC_KEY_SIZE_DIP + BASIC_KEY_GAP_DIP);
                let rect = snap_rect(RectF::new(
                    x_dip * scale,
                    y_dip * scale,
                    BASIC_KEY_SIZE_DIP * scale,
                    BASIC_KEY_SIZE_DIP * scale,
                ));
                keys.push(KeyRect {
                    key,
                    rect,
                    radius: BASIC_KEY_RADIUS_DIP * scale,
                });
            }
        }
        let keys: [KeyRect; 20] = keys.try_into().expect("Basic 4x5 grid always has 20 keys");

        // 10×5 Scientific capsule grid (`final.mp4`).
        let sci_keys = if !prog_mode && mt >= 0.5 {
            let sci_top_dip = body_h_dip - PAD_DIP - (5.0 * SCI_KEY_H_DIP + 4.0 * SCI_KEY_GAP_DIP);
            let mut list = Vec::with_capacity(50);
            for (r, row) in SciKey::GRID.iter().enumerate() {
                for (c, &key) in row.iter().enumerate() {
                    let group_extra = if c >= 6 { SCI_GROUP_GAP_DIP } else { 0.0 };
                    let x_dip = main_x_dip
                        + PAD_DIP
                        + c as f32 * (SCI_KEY_W_DIP + SCI_KEY_GAP_DIP)
                        + group_extra;
                    let y_dip = sci_top_dip + r as f32 * (SCI_KEY_H_DIP + SCI_KEY_GAP_DIP);
                    let rect = snap_rect(RectF::new(
                        x_dip * scale,
                        y_dip * scale,
                        SCI_KEY_W_DIP * scale,
                        SCI_KEY_H_DIP * scale,
                    ));
                    list.push(SciKeyRect {
                        key,
                        rect,
                        radius: SCI_KEY_RADIUS_DIP * scale,
                    });
                }
            }
            list
        } else {
            Vec::new()
        };

        // Programmer 7×6 capsule grid + 2×2 Base readouts + Control strip + optional 64-bit panel.
        let prog = prog_mode.then(|| {
            let char_badge_rect = snap_rect(RectF::new(
                (main_x_dip + 16.0) * scale,
                60.0 * scale,
                92.0 * scale,
                24.0 * scale,
            ));

            let half_w = (pane_w_dip - PAD_DIP * 2.0 - 8.0) * 0.5;
            let base_rows = [
                (
                    ProgBase::Hex,
                    snap_rect(RectF::new((main_x_dip + PAD_DIP) * scale, 98.0 * scale, half_w * scale, 24.0 * scale)),
                ),
                (
                    ProgBase::Dec,
                    snap_rect(RectF::new((main_x_dip + PAD_DIP + half_w + 8.0) * scale, 98.0 * scale, half_w * scale, 24.0 * scale)),
                ),
                (
                    ProgBase::Oct,
                    snap_rect(RectF::new((main_x_dip + PAD_DIP) * scale, 126.0 * scale, half_w * scale, 24.0 * scale)),
                ),
                (
                    ProgBase::Bin,
                    snap_rect(RectF::new((main_x_dip + PAD_DIP + half_w + 8.0) * scale, 126.0 * scale, half_w * scale, 24.0 * scale)),
                ),
            ];

            let widths = [46.0f32, 38.0, 56.0, 96.0, 78.0, 114.0];
            let toggle_kinds = [
                ProgToggle::Not,
                ProgToggle::Negate,
                ProgToggle::WordSize,
                ProgToggle::Signed,
                ProgToggle::CharView,
                ProgToggle::BinaryPanel,
            ];
            let total_tw: f32 = widths.iter().sum::<f32>() + 5.0 * 6.0;
            let mut tx = main_x_dip + PAD_DIP + ((pane_w_dip - PAD_DIP * 2.0 - total_tw) * 0.5).max(0.0);
            let mut toggles_vec = Vec::with_capacity(6);
            for (kind, w_dip) in toggle_kinds.into_iter().zip(widths) {
                toggles_vec.push((
                    kind,
                    snap_rect(RectF::new(tx * scale, 160.0 * scale, w_dip * scale, 24.0 * scale)),
                ));
                tx += w_dip + 6.0;
            }
            let toggles: [(ProgToggle, RectF); 6] =
                toggles_vec.try_into().expect("Programmer toggle strip always has 6 items");

            let (binary_panel, bits) = if prog_show_binary {
                let panel = snap_rect(RectF::new(
                    (main_x_dip + PAD_DIP) * scale,
                    191.0 * scale,
                    (pane_w_dip - PAD_DIP * 2.0) * scale,
                    PROG_BINARY_PANEL_H_DIP * scale,
                ));
                let cell_w = 12.5f32;
                let cell_h = 17.0f32;
                let nibble_gap = 8.0f32;
                let bit_gap = 0.5f32;
                let row_span = 32.0 * cell_w + 7.0 * nibble_gap + 24.0 * bit_gap;
                let start_x_dip = main_x_dip + (pane_w_dip - row_span) * 0.5;
                let mut bit_rects = Vec::with_capacity(64);
                for row_idx in 0..2 {
                    let y_dip = if row_idx == 0 { 197.0 } else { 226.0 };
                    let mut x_dip = start_x_dip;
                    for col in 0..32 {
                        let bit = (63 - row_idx * 32 - col) as u8;
                        bit_rects.push((
                            bit,
                            snap_rect(RectF::new(x_dip * scale, y_dip * scale, cell_w * scale, cell_h * scale)),
                        ));
                        x_dip += cell_w + if col % 4 == 3 { nibble_gap } else { bit_gap };
                    }
                }
                (Some(panel), bit_rects)
            } else {
                (None, Vec::new())
            };

            let grid_w_dip = 7.0 * PROG_KEY_W_DIP + 6.0 * PROG_KEY_GAP_DIP + 2.0 * PROG_GROUP_GAP_DIP;
            let grid_x0_dip = main_x_dip + (pane_w_dip - grid_w_dip) * 0.5;
            let grid_top_dip = body_h_dip - PAD_DIP - (6.0 * PROG_KEY_H_DIP + 5.0 * PROG_KEY_GAP_DIP);
            let mut pkeys = Vec::with_capacity(42);
            for (r, row) in ProgKey::GRID.iter().enumerate() {
                for (c, &key) in row.iter().enumerate() {
                    let group_extra = if c >= 6 {
                        PROG_GROUP_GAP_DIP * 2.0
                    } else if c >= 2 {
                        PROG_GROUP_GAP_DIP
                    } else {
                        0.0
                    };
                    let x_dip = grid_x0_dip
                        + c as f32 * (PROG_KEY_W_DIP + PROG_KEY_GAP_DIP)
                        + group_extra;
                    let y_dip = grid_top_dip + r as f32 * (PROG_KEY_H_DIP + PROG_KEY_GAP_DIP);
                    let rect = snap_rect(RectF::new(
                        x_dip * scale,
                        y_dip * scale,
                        PROG_KEY_W_DIP * scale,
                        PROG_KEY_H_DIP * scale,
                    ));
                    pkeys.push((key, rect, PROG_KEY_RADIUS_DIP * scale));
                }
            }
            ProgLayout {
                base_rows,
                toggles,
                char_badge_rect,
                binary_panel,
                bits,
                keys: pkeys,
            }
        });

        // History list items (only laid out when sidebar is visible).
        let (sidebar_list_rect, history_items, history_content_h, history_max_scroll) =
            if let Some(card) = sidebar_card {
                let list_x = card.x + 6.0 * scale;
                let list_y = card.y + 42.0 * scale;
                let list_w = (card.width - 12.0 * scale).max(1.0);
                let list_h = (card.bottom() - 8.0 * scale - list_y).max(1.0);
                let list_rect = RectF::new(list_x, list_y, list_w, list_h);

                let mut items = Vec::new();
                let mut cursor_y = 0.0f32;
                let mut prev_bucket: Option<(HistoryBucket, i32, u8)> = None;
                let header_h = (HISTORY_HEADER_H_DIP * scale).round();
                let row_h = (HISTORY_ROW_H_DIP * scale).round();
                for entry in entries {
                    let b = calc_core::bucket_for(
                        entry.timestamp_unix_s,
                        now_unix_s,
                        utc_offset_secs,
                    );
                    let group = match b {
                        HistoryBucket::MonthYear { year, month } => (b, year, month),
                        other => (other, 0, 0),
                    };
                    if prev_bucket != Some(group) {
                        let divider_before = prev_bucket.is_some();
                        if divider_before {
                            cursor_y += (6.0 * scale).round();
                        }
                        items.push(HistoryItemLayout::Header {
                            bucket: b,
                            year: group.1,
                            month: group.2,
                            rect: RectF::new(list_x, list_y + cursor_y, list_w, header_h),
                            divider_before,
                        });
                        cursor_y += header_h;
                        prev_bucket = Some(group);
                    }
                    items.push(HistoryItemLayout::Entry {
                        id: entry.id,
                        rect: RectF::new(list_x, list_y + cursor_y, list_w, row_h),
                    });
                    cursor_y += row_h + (2.0 * scale).round();
                }
                let max_scroll = (cursor_y - list_h).max(0.0);
                let clamped = history_scroll_px.clamp(0.0, max_scroll);
                if clamped > 0.0 {
                    for item in &mut items {
                        match item {
                            HistoryItemLayout::Header { rect, .. }
                            | HistoryItemLayout::Entry { rect, .. } => rect.y -= clamped,
                        }
                    }
                }
                (Some(list_rect), items, cursor_y, max_scroll)
            } else {
                (None, Vec::new(), 0.0, 0.0)
            };

        Self {
            scale,
            body_w_dip,
            body_h_dip,
            body_rect,
            sidebar_card,
            sidebar_list_rect,
            history_items,
            history_content_h,
            history_max_scroll,
            traffic_lights,
            sidebar_btn,
            trash_btn,
            overflow_btn,
            mode_btn,
            secondary_display,
            primary_display,
            angle_badge_rect,
            rpn_z_rect,
            rpn_y_rect,
            rpn_pills,
            keys,
            sci_keys,
            prog,
            convert,
            rpn_enabled: !prog_mode && !conv_on && rpn_enabled,
        }
    }

    pub(crate) fn capabilities(modal_open: bool) -> WindowCapabilities {
        WindowCapabilities {
            closable: !modal_open,
            minimizable: !modal_open,
            maximizable: false,
            resizable: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn key_rect(&self, key: BasicKey) -> RectF {
        self.keys
            .iter()
            .find(|k| k.key == key)
            .map_or(RectF::new(0.0, 0.0, 0.0, 0.0), |k| k.rect)
    }

    pub(crate) fn history_row_rect(&self, id: u64) -> Option<RectF> {
        self.history_items.iter().find_map(|item| match *item {
            HistoryItemLayout::Entry { id: eid, rect } if eid == id => Some(rect),
            _ => None,
        })
    }

    /// Hit-tests a body-local physical pixel coordinate.
    pub(crate) fn hit_test(&self, x: f32, y: f32) -> Option<CalcHit> {
        if let Some(kind) = self.traffic_lights.hit_button(x, y) {
            return Some(match kind {
                mako_chrome::TrafficLightKind::Close => CalcHit::Close,
                mako_chrome::TrafficLightKind::Minimize => CalcHit::Minimize,
                mako_chrome::TrafficLightKind::Maximize => CalcHit::Maximize,
            });
        }
        if self.sidebar_btn.contains(x, y) {
            return Some(CalcHit::SidebarToggle);
        }
        if self.trash_btn.is_some_and(|r| r.contains(x, y)) {
            return Some(CalcHit::Trash);
        }
        if self.overflow_btn.is_some_and(|r| r.contains(x, y)) {
            return Some(CalcHit::Overflow);
        }
        if self.mode_btn.contains(x, y) {
            return Some(CalcHit::ModeButton);
        }
        if let Some(conv) = &self.convert {
            if conv.swap_btn.contains(x, y) {
                return Some(CalcHit::ConvertSwap);
            }
            if conv.category_btn.contains(x, y) {
                return Some(CalcHit::ConvertCategory);
            }
            if conv.from_unit_btn.contains(x, y) {
                return Some(CalcHit::ConvertFromUnit);
            }
            if conv.to_unit_btn.contains(x, y) {
                return Some(CalcHit::ConvertToUnit);
            }
            if conv.from_card.contains(x, y) {
                return Some(CalcHit::ConvertFromField);
            }
            if conv.to_card.contains(x, y) {
                return Some(CalcHit::ConvertToField);
            }
        }
        for &(pill, rect) in &self.rpn_pills {
            if rect.contains(x, y) {
                return Some(CalcHit::RpnPill(pill));
            }
        }
        if let Some(prog) = &self.prog {
            for &(base, rect) in &prog.base_rows {
                if rect.contains(x, y) {
                    return Some(CalcHit::ProgBase(base));
                }
            }
            for &(tog, rect) in &prog.toggles {
                if rect.contains(x, y) {
                    return Some(CalcHit::ProgToggle(tog));
                }
            }
            for &(bit, rect) in &prog.bits {
                if rect.contains(x, y) {
                    return Some(CalcHit::ProgBit(bit));
                }
            }
            for &(key, rect, _) in &prog.keys {
                if rect.contains(x, y) {
                    return Some(CalcHit::ProgKey(key));
                }
            }
        } else if !self.sci_keys.is_empty() {
            for k in &self.sci_keys {
                if k.rect.contains(x, y) {
                    return Some(CalcHit::SciKey(k.key));
                }
            }
        } else {
            for k in &self.keys {
                // Circular hit test matches the visual button silhouette accurately.
                let dx = x - k.rect.center_x();
                let dy = y - k.rect.center_y();
                if dx * dx + dy * dy <= k.radius * k.radius {
                    return Some(CalcHit::Key(k.key));
                }
            }
        }
        if let Some(list_rect) = self.sidebar_list_rect
            && list_rect.contains(x, y)
        {
            for item in &self.history_items {
                if let HistoryItemLayout::Entry { id, rect } = *item
                    && rect.contains(x, y)
                {
                    return Some(CalcHit::HistoryRow(id));
                }
            }
        }
        if self.primary_display.contains(x, y) || self.secondary_display.contains(x, y) {
            return Some(CalcHit::Display);
        }
        None
    }

    /// True if `(x, y)` sits inside the draggable window background (excluding interactive items).
    pub(crate) fn is_drag_area(&self, x: f32, y: f32) -> bool {
        self.body_rect.contains(x, y)
            && self.hit_test(x, y).is_none()
            && y < self.primary_display.bottom()
    }

    /// Deterministic keyboard Tab traversal order covering every visible interactive control.
    pub(crate) fn tab_order(&self) -> Vec<CalcHit> {
        let mut order = Vec::with_capacity(24);
        order.push(CalcHit::SidebarToggle);
        if self.trash_btn.is_some() {
            order.push(CalcHit::Trash);
        }
        order.push(CalcHit::ModeButton);
        if self.convert.is_some() {
            order.push(CalcHit::ConvertCategory);
            order.push(CalcHit::ConvertFromUnit);
            order.push(CalcHit::ConvertFromField);
            order.push(CalcHit::ConvertSwap);
            order.push(CalcHit::ConvertToUnit);
            order.push(CalcHit::ConvertToField);
        }
        for &(pill, _) in &self.rpn_pills {
            order.push(CalcHit::RpnPill(pill));
        }
        if let Some(prog) = &self.prog {
            for &(base, _) in &prog.base_rows {
                order.push(CalcHit::ProgBase(base));
            }
            for &(tog, _) in &prog.toggles {
                order.push(CalcHit::ProgToggle(tog));
            }
            for &(key, _, _) in &prog.keys {
                order.push(CalcHit::ProgKey(key));
            }
        } else if !self.sci_keys.is_empty() {
            for row in &SciKey::GRID {
                for &key in row {
                    order.push(CalcHit::SciKey(key));
                }
            }
        } else {
            for row in &BasicKey::GRID {
                for &key in row {
                    order.push(CalcHit::Key(key));
                }
            }
        }
        order
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use calc_core::CalcMode;

    #[test]
    fn basic_and_history_dimensions_match_spec_exactly() {
        let closed = CalcLayout::compute(1.0, 0.0, &[], 1_700_000_000, 0, 0.0, Language::PtBr);
        assert_eq!((closed.body_rect.width, closed.body_rect.height), (232.0, 378.0));
        assert!(closed.sidebar_card.is_none());
        assert!(closed.trash_btn.is_none());
        assert_eq!(closed.keys.len(), 20);
        // Check exact 12 + 4*46 + 3*8 + 12 = 232 DIP symmetry.
        assert_eq!(closed.key_rect(BasicKey::Backspace).x, 12.0);
        assert_eq!(closed.key_rect(BasicKey::Divide).right(), 220.0);
        assert_eq!(closed.key_rect(BasicKey::Equals).bottom(), 366.0);

        // Open sidebar at 100%, 150%, 200% DPI.
        let open = CalcLayout::compute(1.0, 1.0, &[], 1_700_000_000, 0, 0.0, Language::PtBr);
        assert_eq!((open.body_rect.width, open.body_rect.height), (460.0, 378.0));
        let card = open.sidebar_card.unwrap();
        assert_eq!((card.x, card.y, card.width, card.height), (8.0, 8.0, 220.0, 362.0));
        assert!(open.trash_btn.is_some());
        // Header controls relocate inside the sidebar card.
        assert!(open.sidebar_btn.right() <= card.right());
        assert!(open.trash_btn.unwrap().x >= card.x);
        // Mode button stays top-right of the entire window.
        assert_eq!(open.mode_btn.right(), 448.0);

        let open_150 = CalcLayout::compute(1.5, 1.0, &[], 1_700_000_000, 0, 0.0, Language::PtBr);
        assert_eq!((open_150.body_rect.width, open_150.body_rect.height), (690.0, 567.0));
        let open_200 = CalcLayout::compute(2.0, 1.0, &[], 1_700_000_000, 0, 0.0, Language::PtBr);
        assert_eq!((open_200.body_rect.width, open_200.body_rect.height), (920.0, 756.0));
    }

    #[test]
    fn overflow_button_appears_during_narrow_sidebar_transition() {
        let mid = CalcLayout::compute(1.0, 0.22, &[], 1_700_000_000, 0, 0.0, Language::PtBr);
        assert!(mid.overflow_btn.is_some());
        let closed = CalcLayout::compute(1.0, 0.0, &[], 1_700_000_000, 0, 0.0, Language::PtBr);
        assert!(closed.overflow_btn.is_none());
        let open = CalcLayout::compute(1.0, 1.0, &[], 1_700_000_000, 0, 0.0, Language::PtBr);
        assert!(open.overflow_btn.is_none());
    }

    #[test]
    fn circular_hit_test_and_tab_order_cover_all_controls() {
        let entries = vec![HistoryEntry {
            id: 42,
            timestamp_unix_s: 1_700_000_000,
            expr_plain: "200+15%".into(),
            tokens: Vec::new(),
            result_exact: "230".into(),
            mode: CalcMode::Basic,
        }];
        let layout = CalcLayout::compute(1.0, 1.0, &entries, 1_700_000_000, 0, 0.0, Language::PtBr);
        let div = layout.key_rect(BasicKey::Divide);
        assert_eq!(layout.hit_test(div.center_x(), div.center_y()), Some(CalcHit::Key(BasicKey::Divide)));
        // Far corner outside circular silhouette must NOT hit the circular key.
        assert_eq!(layout.hit_test(div.x + 0.5, div.y + 0.5), None);
        // History entry row is hit-testable.
        let row = layout.history_row_rect(42).unwrap();
        assert_eq!(layout.hit_test(row.center_x(), row.center_y()), Some(CalcHit::HistoryRow(42)));
        // Maximize capability is strictly false.
        assert!(!CalcLayout::capabilities(false).maximizable);
        // Tab order includes sidebar, trash, mode, and all 20 keys.
        assert_eq!(layout.tab_order().len(), 23);
    }

    #[test]
    fn scientific_10x5_and_rpn_dimensions_match_spec_exact() {
        let sci = CalcLayout::compute_mode(1.0, 0.0, 1.0, false, &[], 1_700_000_000, 0, 0.0, Language::PtBr);
        assert_eq!((sci.body_rect.width, sci.body_rect.height), (592.0, 378.0));
        assert_eq!(sci.sci_keys.len(), 50);
        assert_eq!(sci.sci_keys[0].rect.x, 12.0);
        assert_eq!(sci.sci_keys[9].rect.right(), 580.0);
        // Group gap between col 5 (`mr`) and col 6 (`⌫`) equals 7 + 5 = 12 DIP.
        assert_eq!(sci.sci_keys[6].rect.x - sci.sci_keys[5].rect.right(), 12.0);
        assert_eq!(sci.tab_order().len(), 52);

        let sci_hist = CalcLayout::compute_mode(1.0, 1.0, 1.0, false, &[], 1_700_000_000, 0, 0.0, Language::PtBr);
        assert_eq!((sci_hist.body_rect.width, sci_hist.body_rect.height), (820.0, 378.0));

        let rpn = CalcLayout::compute_mode(1.0, 0.0, 0.0, true, &[], 1_700_000_000, 0, 0.0, Language::PtBr);
        assert_eq!((rpn.body_rect.width, rpn.body_rect.height), (232.0, 424.0));
        assert_eq!(rpn.rpn_pills.len(), 3);
        assert!(rpn.rpn_z_rect.is_some() && rpn.rpn_y_rect.is_some());
    }

    #[test]
    fn programmer_7x6_and_64bit_binary_dimensions_match_spec_exact() {
        let compact = CalcLayout::compute_all(
            1.0, 0.0, 0.0, true, false, false, false, &[], 1_700_000_000, 0, 0.0, Language::EnUs,
        );
        assert_eq!((compact.body_rect.width, compact.body_rect.height), (516.0, 456.0));
        let p = compact.prog.as_ref().unwrap();
        assert_eq!(p.keys.len(), 42);
        assert!(p.binary_panel.is_none());
        assert_eq!(p.keys[0].1.x, 18.0);
        assert_eq!(p.keys[6].1.right(), 498.0);
        assert_eq!(p.keys[2].1.x - p.keys[1].1.right(), PROG_KEY_GAP_DIP + PROG_GROUP_GAP_DIP);
        assert_eq!(p.keys[6].1.x - p.keys[5].1.right(), PROG_KEY_GAP_DIP + PROG_GROUP_GAP_DIP);
        // Header + 4 bases + 6 toggles + 42 keys = 54 tab stops.
        assert_eq!(compact.tab_order().len(), 54);

        let with_bin = CalcLayout::compute_all(
            1.0, 0.0, 0.0, true, true, false, false, &[], 1_700_000_000, 0, 0.0, Language::EnUs,
        );
        assert_eq!((with_bin.body_rect.width, with_bin.body_rect.height), (516.0, 526.0));
        let pb = with_bin.prog.as_ref().unwrap();
        assert_eq!(pb.bits.len(), 64);
        assert!(pb.binary_panel.is_some());
        let (bit63, r63) = pb.bits[0];
        assert_eq!(bit63, 63);
        assert_eq!(with_bin.hit_test(r63.center_x(), r63.center_y()), Some(CalcHit::ProgBit(63)));
        let (bit0, r0) = pb.bits[63];
        assert_eq!(bit0, 0);
        assert_eq!(with_bin.hit_test(r0.center_x(), r0.center_y()), Some(CalcHit::ProgBit(0)));

        // Out-of-base key gating.
        assert!(ProgKey::Digit(0xF).is_enabled(ProgBase::Hex));
        assert!(!ProgKey::Digit(0xA).is_enabled(ProgBase::Dec));
        assert!(!ProgKey::Digit(8).is_enabled(ProgBase::Oct));
        assert!(!ProgKey::Digit(2).is_enabled(ProgBase::Bin));
        assert!(ProgKey::Digit(1).is_enabled(ProgBase::Bin));

        // Convert overlay adds exactly 58 DIP height on Basic and Scientific.
        let conv_basic = CalcLayout::compute_all(
            1.0, 0.0, 0.0, false, false, true, false, &[], 1_700_000_000, 0, 0.0, Language::PtBr,
        );
        assert_eq!((conv_basic.body_rect.width, conv_basic.body_rect.height), (232.0, 436.0));
        let cl = conv_basic.convert.unwrap();
        assert_eq!(conv_basic.hit_test(cl.swap_btn.center_x(), cl.swap_btn.center_y()), Some(CalcHit::ConvertSwap));
        assert_eq!(conv_basic.hit_test(cl.category_btn.center_x(), cl.category_btn.center_y()), Some(CalcHit::ConvertCategory));
        assert_eq!(conv_basic.hit_test(cl.from_unit_btn.center_x(), cl.from_unit_btn.center_y()), Some(CalcHit::ConvertFromUnit));
        assert_eq!(conv_basic.hit_test(cl.to_unit_btn.center_x(), cl.to_unit_btn.center_y()), Some(CalcHit::ConvertToUnit));
        assert_eq!(conv_basic.hit_test(cl.from_value_rect.center_x(), cl.from_value_rect.center_y()), Some(CalcHit::ConvertFromField));
        assert_eq!(conv_basic.hit_test(cl.to_value_rect.center_x(), cl.to_value_rect.center_y()), Some(CalcHit::ConvertToField));
        let conv_sci = CalcLayout::compute_all(
            1.0, 0.0, 1.0, false, false, true, false, &[], 1_700_000_000, 0, 0.0, Language::PtBr,
        );
        assert_eq!((conv_sci.body_rect.width, conv_sci.body_rect.height), (592.0, 436.0));
    }
}
