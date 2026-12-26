//! Expression-first token buffer, PEMDAS stack evaluator (zero heap allocations), relative
//! macOS percentage semantics (`200+15% == 230`), and superscript-aware display formatting.

use serde::{Deserialize, Serialize};
use shell_core::Language;

use crate::decimal::{AngleUnit, CalcDecimal, NumberSeparators, group_integer_digits};

/// Hard cap on tokens kept in a single editable expression (keeps buffers tiny and bounded).
pub const MAX_TOKENS: usize = 128;
/// Fixed operand/operator evaluation stack depth (zero heap allocations during eval).
const MAX_STACK: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    /// `lhs ʸ√ rhs` evaluates as `y`-th root of `lhs` (`lhs.root(rhs)`).
    YRoot,
    /// `lhs logᵧ rhs` evaluates as `log_rhs(lhs)` (`lhs.log_base(rhs)`).
    LogBase,
    /// Scientific entry `a EE b` evaluates as `a * 10^b`.
    Ee,
    Mod,
}

impl BinaryOp {
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Sub => "−",
            Self::Mul => "×",
            Self::Div => "÷",
            Self::Pow => "^",
            Self::YRoot => "ʸ√",
            Self::LogBase => "log_",
            Self::Ee => "e",
            Self::Mod => "mod",
        }
    }

    pub fn apply(self, lhs: CalcDecimal, rhs: CalcDecimal) -> CalcDecimal {
        match self {
            Self::Add => lhs + rhs,
            Self::Sub => lhs - rhs,
            Self::Mul => lhs * rhs,
            Self::Div => lhs / rhs,
            Self::Pow => lhs.pow(rhs),
            Self::YRoot => lhs.root(rhs),
            Self::LogBase => lhs.log_base(rhs),
            Self::Ee => lhs * rhs.pow10(),
            Self::Mod => lhs % rhs,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnaryFn {
    Sqrt,
    Cbrt,
    Sin,
    Cos,
    Tan,
    Asin,
    Acos,
    Atan,
    Sinh,
    Cosh,
    Tanh,
    Asinh,
    Acosh,
    Atanh,
    Ln,
    Log10,
    Log2,
    Exp,
    Pow10,
    Pow2,
    Reciprocal,
}

impl UnaryFn {
    pub fn apply(self, x: CalcDecimal, angle: AngleUnit) -> CalcDecimal {
        match self {
            Self::Sqrt => x.sqrt(),
            Self::Cbrt => x.cbrt(),
            Self::Sin => x.sin(angle),
            Self::Cos => x.cos(angle),
            Self::Tan => x.tan(angle),
            Self::Asin => x.asin(angle),
            Self::Acos => x.acos(angle),
            Self::Atan => x.atan(angle),
            Self::Sinh => x.sinh(),
            Self::Cosh => x.cosh(),
            Self::Tanh => x.tanh(),
            Self::Asinh => x.asinh(),
            Self::Acosh => x.acosh(),
            Self::Atanh => x.atanh(),
            Self::Ln => x.ln(),
            Self::Log10 => x.log10(),
            Self::Log2 => x.log2(),
            Self::Exp => x.exp(),
            Self::Pow10 => x.pow10(),
            Self::Pow2 => CalcDecimal::from_i64(2).pow(x),
            Self::Reciprocal => x.reciprocal(),
        }
    }

    /// Display prefix including opening parenthesis (e.g. `"√("`, `"³√("`, `"sen("`).
    /// Trigonometric labels come from [`FnLabels`] so callers pass `CalculatorStrings` values.
    pub fn prefix_with_labels<'a>(self, labels: &FnLabels<'a>) -> &'a str {
        match self {
            Self::Sqrt => "√(",
            Self::Cbrt => "³√(",
            Self::Sin => labels.sin,
            Self::Cos => labels.cos,
            Self::Tan => labels.tan,
            Self::Asin => labels.asin,
            Self::Acos => labels.acos,
            Self::Atan => labels.atan,
            Self::Sinh => labels.sinh,
            Self::Cosh => labels.cosh,
            Self::Tanh => labels.tanh,
            Self::Asinh => labels.asinh,
            Self::Acosh => labels.acosh,
            Self::Atanh => labels.atanh,
            Self::Ln => "ln(",
            Self::Log10 => "log₁₀(",
            Self::Log2 => "log₂(",
            Self::Exp => "e^(",
            Self::Pow10 => "10^(",
            Self::Pow2 => "2^(",
            Self::Reciprocal => "1/(",
        }
    }
}

/// Localized function display prefixes populated from `shell_core::i18n::CalculatorStrings`.
#[derive(Debug, Clone, Copy)]
pub struct FnLabels<'a> {
    pub sin: &'a str,
    pub cos: &'a str,
    pub tan: &'a str,
    pub asin: &'a str,
    pub acos: &'a str,
    pub atan: &'a str,
    pub sinh: &'a str,
    pub cosh: &'a str,
    pub tanh: &'a str,
    pub asinh: &'a str,
    pub acosh: &'a str,
    pub atanh: &'a str,
}

impl FnLabels<'static> {
    /// Returns localized prefix labels matching `lang` (for tests and invariant display).
    pub const fn for_language(lang: Language) -> Self {
        match lang {
            Language::PtBr | Language::EsEs | Language::ItIt => Self {
                sin: "sen(",
                cos: "cos(",
                tan: "tg(",
                asin: "sen⁻¹(",
                acos: "cos⁻¹(",
                atan: "tg⁻¹(",
                sinh: "senh(",
                cosh: "cosh(",
                tanh: "tgh(",
                asinh: "senh⁻¹(",
                acosh: "cosh⁻¹(",
                atanh: "tgh⁻¹(",
            },
            Language::EnUs | Language::FrFr | Language::DeDe => Self {
                sin: "sin(",
                cos: "cos(",
                tan: "tan(",
                asin: "sin⁻¹(",
                acos: "cos⁻¹(",
                atan: "tan⁻¹(",
                sinh: "sinh(",
                cosh: "cosh(",
                tanh: "tanh(",
                asinh: "sinh⁻¹(",
                acosh: "cosh⁻¹(",
                atanh: "tanh⁻¹(",
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PostfixOp {
    Factorial,
    Square,
    Cube,
    Percent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConstKind {
    Pi,
    E,
}

impl ConstKind {
    pub const fn value(self) -> CalcDecimal {
        match self {
            Self::Pi => CalcDecimal::PI,
            Self::E => CalcDecimal::E,
        }
    }

    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Pi => "π",
            Self::E => "e",
        }
    }
}

/// Atomic expression token edited directly by keypad and keyboard input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "k", content = "v", rename_all = "snake_case")]
pub enum Token {
    Digit(u8),
    Dot,
    NegSign,
    LParen,
    RParen,
    Const(ConstKind),
    Bin(BinaryOp),
    Fn(UnaryFn),
    Post(PostfixOp),
    /// Opens a visual superscript exponent group (e.g. `2` `Pow` `SupStart` `1` `0` `SupEnd`).
    SupStart,
    /// Closes the active visual superscript exponent group.
    SupEnd,
}

impl Token {
    /// True if this token finishes a value expression (so a following value implies multiplication).
    #[inline]
    pub const fn ends_value(self) -> bool {
        matches!(
            self,
            Self::Digit(_)
                | Self::Dot
                | Self::RParen
                | Self::Const(_)
                | Self::Post(_)
                | Self::SupEnd
        )
    }

    /// True if this token starts a value expression.
    #[inline]
    pub const fn starts_value(self) -> bool {
        matches!(
            self,
            Self::Digit(_) | Self::Dot | Self::LParen | Self::Const(_) | Self::Fn(_)
        )
    }
}

/// Styled display span allowing the renderer to draw real superscripts (`2¹⁰`, `π×5²`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplaySpan {
    pub text: String,
    pub superscript: bool,
}

/// Result of evaluating an expression buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EvalOutcome {
    pub value: CalcDecimal,
    /// Last top-level `(op, rhs)` used so repeated `=` reapplies the operation.
    pub repeat_binary: Option<(BinaryOp, CalcDecimal)>,
}

/// Reusable expression token buffer (cleared in place to avoid per-keystroke allocations).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ExprBuf {
    tokens: Vec<Token>,
}

impl ExprBuf {
    pub fn with_capacity() -> Self {
        Self {
            tokens: Vec::with_capacity(MAX_TOKENS),
        }
    }

    #[inline]
    pub fn tokens(&self) -> &[Token] {
        &self.tokens
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.tokens.len()
    }

    pub fn clear(&mut self) {
        self.tokens.clear();
    }

    pub fn replace_from_slice(&mut self, tokens: &[Token]) {
        self.tokens.clear();
        let take = tokens.len().min(MAX_TOKENS);
        self.tokens.extend_from_slice(&tokens[..take]);
    }

    /// Number of currently unclosed superscript groups.
    pub fn open_superscripts(&self) -> usize {
        let mut depth = 0usize;
        for &tok in &self.tokens {
            match tok {
                Token::SupStart => depth += 1,
                Token::SupEnd => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        depth
    }

    /// Number of unclosed opening parentheses (`(` and `Fn(`).
    pub fn open_parens(&self) -> usize {
        let mut depth = 0usize;
        for &tok in &self.tokens {
            match tok {
                Token::LParen | Token::Fn(_) => depth += 1,
                Token::RParen => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        depth
    }

    /// True if the last token is a binary operator.
    pub fn ends_with_binop(&self) -> bool {
        matches!(self.tokens.last(), Some(Token::Bin(_)))
    }

    /// Closes any active superscript group before appending a normal-baseline operator or `)`.
    pub fn close_superscript_if_open(&mut self) {
        while self.open_superscripts() > 0 && self.tokens.len() < MAX_TOKENS {
            self.tokens.push(Token::SupEnd);
        }
    }

    pub fn push(&mut self, token: Token) -> bool {
        if self.tokens.len() >= MAX_TOKENS {
            return false;
        }
        self.tokens.push(token);
        true
    }

    pub fn pop(&mut self) -> Option<Token> {
        let popped = self.tokens.pop()?;
        // If we deleted the closing SupEnd, or deleted the last token inside a SupStart, tidy up.
        if matches!(popped, Token::SupEnd) {
            return self.tokens.pop();
        }
        if matches!(self.tokens.last(), Some(Token::SupStart)) {
            self.tokens.pop();
            if matches!(self.tokens.last(), Some(Token::Bin(BinaryOp::Pow))) {
                self.tokens.pop();
            }
        }
        Some(popped)
    }

    /// True if the trailing numeric literal already contains a decimal separator.
    pub fn current_number_has_dot(&self) -> bool {
        for &tok in self.tokens.iter().rev() {
            match tok {
                Token::Digit(_) => continue,
                Token::Dot => return true,
                _ => return false,
            }
        }
        false
    }

    /// Removes a lone leading zero inside the current numeric literal when typing a new digit.
    pub fn strip_leading_zero_if_lone(&mut self) {
        if self.tokens.last() == Some(&Token::Digit(0)) {
            let prev = self.tokens.len().checked_sub(2).and_then(|i| self.tokens.get(i));
            if !matches!(prev, Some(Token::Digit(_) | Token::Dot)) {
                self.tokens.pop();
            }
        }
    }

    /// Formats the trailing binary operator pending evaluation (for highlighting orange keys).
    pub fn pending_binary_op(&self) -> Option<BinaryOp> {
        match self.tokens.last() {
            Some(Token::Bin(op)) => Some(*op),
            _ => None,
        }
    }

    /// Inserts a decimal literal representing `value` (used when chaining after `=`).
    pub fn set_from_decimal(&mut self, value: CalcDecimal) {
        self.tokens.clear();
        if !value.is_finite() {
            return;
        }
        let s = value.to_exact_string();
        if s == "0" {
            self.tokens.push(Token::Digit(0));
            return;
        }
        let (neg, rest) = match s.strip_prefix('-') {
            Some(r) => (true, r),
            None => (false, s.as_str()),
        };
        if neg {
            self.tokens.push(Token::NegSign);
        }
        // Expand small exponents back to plain digits; keep large/tiny exponents in `EE` form.
        let (mant, exp) = match rest.find('e') {
            Some(idx) => (&rest[..idx], rest[idx + 1..].parse::<i32>().unwrap_or(0)),
            None => (rest, 0),
        };
        if exp >= 0 && exp as usize + mant.len() <= 34 {
            for b in mant.bytes() {
                if b.is_ascii_digit() {
                    let _ = self.push(Token::Digit(b - b'0'));
                }
            }
            for _ in 0..exp {
                let _ = self.push(Token::Digit(0));
            }
        } else if exp < 0 && (-exp) as usize <= 18 {
            let frac = (-exp) as usize;
            if mant.len() > frac {
                let split = mant.len() - frac;
                for b in mant[..split].bytes() {
                    let _ = self.push(Token::Digit(b - b'0'));
                }
                let _ = self.push(Token::Dot);
                for b in mant[split..].bytes() {
                    let _ = self.push(Token::Digit(b - b'0'));
                }
            } else {
                let _ = self.push(Token::Digit(0));
                let _ = self.push(Token::Dot);
                for _ in 0..(frac - mant.len()) {
                    let _ = self.push(Token::Digit(0));
                }
                for b in mant.bytes() {
                    let _ = self.push(Token::Digit(b - b'0'));
                }
            }
        } else {
            let bytes = mant.as_bytes();
            let _ = self.push(Token::Digit(bytes[0] - b'0'));
            if bytes.len() > 1 {
                let _ = self.push(Token::Dot);
                for &b in &bytes[1..] {
                    let _ = self.push(Token::Digit(b - b'0'));
                }
            }
            let sci_exp = exp + mant.len() as i32 - 1;
            let _ = self.push(Token::Bin(BinaryOp::Ee));
            if sci_exp < 0 {
                let _ = self.push(Token::NegSign);
            }
            for b in sci_exp.unsigned_abs().to_string().bytes() {
                let _ = self.push(Token::Digit(b - b'0'));
            }
        }
    }

    /// Evaluates the expression with PEMDAS precedence and macOS relative `%` semantics.
    pub fn evaluate(&self, angle: AngleUnit) -> EvalOutcome {
        if self.tokens.is_empty() {
            return EvalOutcome {
                value: CalcDecimal::ZERO,
                repeat_binary: None,
            };
        }
        evaluate_tokens(&self.tokens, angle)
    }

    /// Renders this expression into baseline/superscript spans ready for `scene.rs`.
    pub fn format_spans(
        &self,
        lang: Language,
        use_thousands: bool,
        labels: &FnLabels<'_>,
    ) -> Vec<DisplaySpan> {
        let sep = NumberSeparators::for_language(lang);
        let mut spans: Vec<DisplaySpan> = Vec::with_capacity(4);
        let mut sup_depth = 0usize;
        let mut i = 0usize;

        let push_text = |spans: &mut Vec<DisplaySpan>, text: &str, sup: bool| {
            if text.is_empty() {
                return;
            }
            if let Some(last) = spans.last_mut()
                && last.superscript == sup
            {
                last.text.push_str(text);
                return;
            }
            spans.push(DisplaySpan {
                text: text.to_string(),
                superscript: sup,
            });
        };

        while i < self.tokens.len() {
            match self.tokens[i] {
                Token::Digit(_) | Token::Dot => {
                    let mut int_part = String::new();
                    let mut frac_part = String::new();
                    let mut saw_dot = false;
                    while i < self.tokens.len() {
                        match self.tokens[i] {
                            Token::Digit(d) => {
                                let ch = (b'0' + d) as char;
                                if saw_dot {
                                    frac_part.push(ch);
                                } else {
                                    int_part.push(ch);
                                }
                                i += 1;
                            }
                            Token::Dot if !saw_dot => {
                                saw_dot = true;
                                i += 1;
                            }
                            _ => break,
                        }
                    }
                    let is_sup = sup_depth > 0;
                    if use_thousands && !is_sup {
                        push_text(&mut spans, &group_integer_digits(&int_part, sep.thousands), false);
                    } else {
                        push_text(&mut spans, &int_part, is_sup);
                    }
                    if saw_dot {
                        let mut buf = [0u8; 4];
                        push_text(&mut spans, sep.decimal.encode_utf8(&mut buf), is_sup);
                        push_text(&mut spans, &frac_part, is_sup);
                    }
                    continue;
                }
                Token::NegSign => push_text(&mut spans, "−", sup_depth > 0),
                Token::LParen => push_text(&mut spans, "(", sup_depth > 0),
                Token::RParen => push_text(&mut spans, ")", sup_depth > 0),
                Token::Const(c) => push_text(&mut spans, c.symbol(), sup_depth > 0),
                Token::Bin(BinaryOp::Pow) => {
                    // Omit `^` when immediately followed by a visual superscript group (`2¹⁰`).
                    if !matches!(self.tokens.get(i + 1), Some(Token::SupStart)) {
                        push_text(&mut spans, "^", sup_depth > 0);
                    }
                }
                Token::Bin(op) => push_text(&mut spans, op.symbol(), sup_depth > 0),
                Token::Fn(f) => push_text(&mut spans, f.prefix_with_labels(labels), sup_depth > 0),
                Token::Post(PostOp::Factorial) => push_text(&mut spans, "!", sup_depth > 0),
                Token::Post(PostOp::Square) => push_text(&mut spans, "2", true),
                Token::Post(PostOp::Cube) => push_text(&mut spans, "3", true),
                Token::Post(PostOp::Percent) => push_text(&mut spans, "%", sup_depth > 0),
                Token::SupStart => sup_depth += 1,
                Token::SupEnd => sup_depth = sup_depth.saturating_sub(1),
            }
            i += 1;
        }
        if spans.is_empty() {
            spans.push(DisplaySpan {
                text: "0".to_string(),
                superscript: false,
            });
        }
        spans
    }

    /// Flattens display spans to a single plain string (with Unicode superscript digits for history).
    pub fn format_plain(
        &self,
        lang: Language,
        use_thousands: bool,
        labels: &FnLabels<'_>,
    ) -> String {
        let spans = self.format_spans(lang, use_thousands, labels);
        let mut out = String::new();
        for span in spans {
            if span.superscript {
                for ch in span.text.chars() {
                    out.push(to_superscript_char(ch));
                }
            } else {
                out.push_str(&span.text);
            }
        }
        out
    }
}

use PostfixOp as PostOp;

const fn to_superscript_char(ch: char) -> char {
    match ch {
        '0' => '⁰',
        '1' => '¹',
        '2' => '²',
        '3' => '³',
        '4' => '⁴',
        '5' => '⁵',
        '6' => '⁶',
        '7' => '⁷',
        '8' => '⁸',
        '9' => '⁹',
        '+' => '⁺',
        '-' | '−' => '⁻',
        '(' => '⁽',
        ')' => '⁾',
        _ => ch,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EvalAtom {
    Number(CalcDecimal),
    Const(ConstKind),
    LParen,
    RParen,
    Fn(UnaryFn),
    Bin(BinaryOp),
    UnaryMinus,
    Post(PostfixOp),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StackOp {
    LParen,
    Fn(UnaryFn),
    Bin(BinaryOp),
    UnaryMinus,
}

impl StackOp {
    const fn precedence(self) -> u8 {
        match self {
            Self::LParen | Self::Fn(_) => 0,
            Self::Bin(BinaryOp::Add | BinaryOp::Sub) => 1,
            Self::Bin(BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod) => 2,
            Self::UnaryMinus => 3,
            Self::Bin(BinaryOp::Pow | BinaryOp::YRoot | BinaryOp::LogBase) => 4,
            Self::Bin(BinaryOp::Ee) => 5,
        }
    }

    const fn right_assoc(self) -> bool {
        matches!(
            self,
            Self::UnaryMinus | Self::Bin(BinaryOp::Pow | BinaryOp::YRoot | BinaryOp::LogBase)
        )
    }
}

/// Evaluates `tokens` using fixed-size stack arrays (zero heap allocations).
fn evaluate_tokens(tokens: &[Token], angle: AngleUnit) -> EvalOutcome {
    let mut vals = [CalcDecimal::ZERO; MAX_STACK];
    let mut val_pct = [false; MAX_STACK];
    let mut vlen = 0usize;

    let mut ops = [StackOp::LParen; MAX_STACK];
    let mut olen = 0usize;

    let mut last_top_bin: Option<(BinaryOp, CalcDecimal)> = None;
    let mut expect_value = true;
    let mut i = 0usize;

    let apply_top = |vals: &mut [CalcDecimal; MAX_STACK],
                     val_pct: &mut [bool; MAX_STACK],
                     vlen: &mut usize,
                     ops: &mut [StackOp; MAX_STACK],
                     olen: &mut usize,
                     last_top_bin: &mut Option<(BinaryOp, CalcDecimal)>|
     -> bool {
        if *olen == 0 {
            return false;
        }
        let op = ops[*olen - 1];
        match op {
            StackOp::LParen | StackOp::Fn(_) => false,
            StackOp::UnaryMinus => {
                if *vlen < 1 {
                    return false;
                }
                *olen -= 1;
                vals[*vlen - 1] = vals[*vlen - 1].negate();
                val_pct[*vlen - 1] = false;
                true
            }
            StackOp::Bin(bop) => {
                if *vlen < 2 {
                    return false;
                }
                *olen -= 1;
                let rhs_raw = vals[*vlen - 1];
                let rhs_is_pct = val_pct[*vlen - 1];
                let lhs = vals[*vlen - 2];
                // macOS relative `%`: `200 + 15%` -> `200 + (200 * 0.15)` = `230`.
                let rhs = if rhs_is_pct && matches!(bop, BinaryOp::Add | BinaryOp::Sub) {
                    lhs * rhs_raw
                } else {
                    rhs_raw
                };
                if *olen == 0 {
                    *last_top_bin = Some((bop, rhs));
                }
                vals[*vlen - 2] = bop.apply(lhs, rhs);
                val_pct[*vlen - 2] = false;
                *vlen -= 1;
                true
            }
        }
    };

    let push_op = |new_op: StackOp,
                   vals: &mut [CalcDecimal; MAX_STACK],
                   val_pct: &mut [bool; MAX_STACK],
                   vlen: &mut usize,
                   ops: &mut [StackOp; MAX_STACK],
                   olen: &mut usize,
                   last_top_bin: &mut Option<(BinaryOp, CalcDecimal)>|
     -> bool {
        if !new_op.right_assoc() {
            while *olen > 0 {
                let top = ops[*olen - 1];
                if matches!(top, StackOp::LParen | StackOp::Fn(_)) {
                    break;
                }
                if top.precedence() >= new_op.precedence() {
                    if !apply_top(vals, val_pct, vlen, ops, olen, last_top_bin) {
                        return false;
                    }
                } else {
                    break;
                }
            }
        } else if matches!(new_op, StackOp::Bin(BinaryOp::Pow | BinaryOp::YRoot | BinaryOp::LogBase)) {
            // Pow binds tighter than unary minus (`-2^2 == -(2^2)`), looser than `Ee`.
            while *olen > 0 {
                let top = ops[*olen - 1];
                if matches!(top, StackOp::Bin(BinaryOp::Ee)) {
                    if !apply_top(vals, val_pct, vlen, ops, olen, last_top_bin) {
                        return false;
                    }
                } else {
                    break;
                }
            }
        }
        if *olen >= MAX_STACK {
            return false;
        }
        ops[*olen] = new_op;
        *olen += 1;
        true
    };

    let mut atoms = [EvalAtom::LParen; MAX_TOKENS];
    let mut alen = 0usize;
    let mut prev_ended_value = false;

    while i < tokens.len() {
        let tok = tokens[i];
        let atom = match tok {
            Token::SupStart => {
                // Treat superscript group as parenthesized exponent so `2¹⁰⁺¹` evaluates `2^(10+1)`.
                i += 1;
                if alen >= MAX_TOKENS {
                    return error_outcome();
                }
                atoms[alen] = EvalAtom::LParen;
                alen += 1;
                prev_ended_value = false;
                continue;
            }
            Token::SupEnd => {
                i += 1;
                if alen >= MAX_TOKENS {
                    return error_outcome();
                }
                atoms[alen] = EvalAtom::RParen;
                alen += 1;
                prev_ended_value = true;
                continue;
            }
            Token::Digit(_) | Token::Dot => {
                let mut buf = [0u8; 64];
                let mut blen = 0usize;
                let mut saw_dot = false;
                while i < tokens.len() {
                    match tokens[i] {
                        Token::Digit(d) => {
                            if blen < buf.len() {
                                buf[blen] = b'0' + d;
                                blen += 1;
                            }
                            i += 1;
                        }
                        Token::Dot if !saw_dot => {
                            saw_dot = true;
                            if blen < buf.len() {
                                buf[blen] = b'.';
                                blen += 1;
                            }
                            i += 1;
                        }
                        _ => break,
                    }
                }
                let s = core::str::from_utf8(&buf[..blen]).unwrap_or("");
                let num = CalcDecimal::parse_ascii(s).unwrap_or(CalcDecimal::ERROR);
                if prev_ended_value && alen < MAX_TOKENS {
                    atoms[alen] = EvalAtom::Bin(BinaryOp::Mul);
                    alen += 1;
                }
                if alen >= MAX_TOKENS {
                    return error_outcome();
                }
                atoms[alen] = EvalAtom::Number(num);
                alen += 1;
                prev_ended_value = true;
                continue;
            }
            Token::Const(c) => {
                i += 1;
                if prev_ended_value && alen < MAX_TOKENS {
                    atoms[alen] = EvalAtom::Bin(BinaryOp::Mul);
                    alen += 1;
                }
                prev_ended_value = true;
                EvalAtom::Const(c)
            }
            Token::LParen => {
                i += 1;
                if prev_ended_value && alen < MAX_TOKENS {
                    atoms[alen] = EvalAtom::Bin(BinaryOp::Mul);
                    alen += 1;
                }
                prev_ended_value = false;
                EvalAtom::LParen
            }
            Token::Fn(f) => {
                i += 1;
                if prev_ended_value && alen < MAX_TOKENS {
                    atoms[alen] = EvalAtom::Bin(BinaryOp::Mul);
                    alen += 1;
                }
                prev_ended_value = false;
                EvalAtom::Fn(f)
            }
            Token::RParen => {
                i += 1;
                prev_ended_value = true;
                EvalAtom::RParen
            }
            Token::NegSign => {
                i += 1;
                prev_ended_value = false;
                EvalAtom::UnaryMinus
            }
            Token::Bin(op) => {
                i += 1;
                prev_ended_value = false;
                EvalAtom::Bin(op)
            }
            Token::Post(p) => {
                i += 1;
                prev_ended_value = true;
                EvalAtom::Post(p)
            }
        };
        if alen >= MAX_TOKENS {
            return error_outcome();
        }
        atoms[alen] = atom;
        alen += 1;
    }

    // Trailing binary operator (e.g. `200+` followed by `=`) duplicates the evaluated LHS (`200+200`).
    let mut duplicate_lhs_on_end = false;
    for &atom in &atoms[..alen] {
        match atom {
            EvalAtom::Number(n) => {
                if vlen >= MAX_STACK {
                    return error_outcome();
                }
                vals[vlen] = n;
                val_pct[vlen] = false;
                vlen += 1;
                expect_value = false;
                duplicate_lhs_on_end = false;
            }
            EvalAtom::Const(c) => {
                if vlen >= MAX_STACK {
                    return error_outcome();
                }
                vals[vlen] = c.value();
                val_pct[vlen] = false;
                vlen += 1;
                expect_value = false;
                duplicate_lhs_on_end = false;
            }
            EvalAtom::LParen => {
                if olen >= MAX_STACK {
                    return error_outcome();
                }
                ops[olen] = StackOp::LParen;
                olen += 1;
                expect_value = true;
                duplicate_lhs_on_end = false;
            }
            EvalAtom::Fn(f) => {
                if olen >= MAX_STACK {
                    return error_outcome();
                }
                ops[olen] = StackOp::Fn(f);
                olen += 1;
                expect_value = true;
                duplicate_lhs_on_end = false;
            }
            EvalAtom::RParen => {
                while olen > 0 && !matches!(ops[olen - 1], StackOp::LParen | StackOp::Fn(_)) {
                    if !apply_top(&mut vals, &mut val_pct, &mut vlen, &mut ops, &mut olen, &mut last_top_bin) {
                        return error_outcome();
                    }
                }
                if olen > 0 {
                    let open = ops[olen - 1];
                    olen -= 1;
                    if let StackOp::Fn(f) = open {
                        if vlen < 1 {
                            return error_outcome();
                        }
                        vals[vlen - 1] = f.apply(vals[vlen - 1], angle);
                        val_pct[vlen - 1] = false;
                    }
                }
                expect_value = false;
                duplicate_lhs_on_end = false;
            }
            EvalAtom::UnaryMinus => {
                if !push_op(
                    StackOp::UnaryMinus,
                    &mut vals,
                    &mut val_pct,
                    &mut vlen,
                    &mut ops,
                    &mut olen,
                    &mut last_top_bin,
                ) {
                    return error_outcome();
                }
                expect_value = true;
            }
            EvalAtom::Bin(op) => {
                if expect_value && op == BinaryOp::Sub {
                    if !push_op(
                        StackOp::UnaryMinus,
                        &mut vals,
                        &mut val_pct,
                        &mut vlen,
                        &mut ops,
                        &mut olen,
                        &mut last_top_bin,
                    ) {
                        return error_outcome();
                    }
                    continue;
                }
                if expect_value && op == BinaryOp::Add {
                    continue;
                }
                if !push_op(
                    StackOp::Bin(op),
                    &mut vals,
                    &mut val_pct,
                    &mut vlen,
                    &mut ops,
                    &mut olen,
                    &mut last_top_bin,
                ) {
                    return error_outcome();
                }
                expect_value = true;
                duplicate_lhs_on_end = true;
            }
            EvalAtom::Post(p) => {
                if vlen < 1 {
                    return error_outcome();
                }
                // Bind postfix tighter than unary minus (`-2² == -4`, `5! == 120`, `15% == 0.15`).
                let cur = vals[vlen - 1];
                match p {
                    PostfixOp::Factorial => {
                        vals[vlen - 1] = cur.factorial();
                        val_pct[vlen - 1] = false;
                    }
                    PostfixOp::Square => {
                        vals[vlen - 1] = cur.square();
                        val_pct[vlen - 1] = false;
                    }
                    PostfixOp::Cube => {
                        vals[vlen - 1] = cur.cube();
                        val_pct[vlen - 1] = false;
                    }
                    PostfixOp::Percent => {
                        vals[vlen - 1] = cur / CalcDecimal::HUNDRED;
                        val_pct[vlen - 1] = true;
                    }
                }
                expect_value = false;
                duplicate_lhs_on_end = false;
            }
        }
    }

    if duplicate_lhs_on_end && (1..MAX_STACK).contains(&vlen) {
        vals[vlen] = vals[vlen - 1];
        val_pct[vlen] = false;
        vlen += 1;
    }

    // Auto-close any unclosed parens / function calls (`√(144` -> `√(144)` -> `12`).
    while olen > 0 {
        match ops[olen - 1] {
            StackOp::LParen => {
                olen -= 1;
            }
            StackOp::Fn(f) => {
                olen -= 1;
                if vlen < 1 {
                    return error_outcome();
                }
                vals[vlen - 1] = f.apply(vals[vlen - 1], angle);
                val_pct[vlen - 1] = false;
            }
            _ => {
                if !apply_top(&mut vals, &mut val_pct, &mut vlen, &mut ops, &mut olen, &mut last_top_bin) {
                    return error_outcome();
                }
            }
        }
    }

    let value = if vlen == 1 {
        vals[0]
    } else if vlen == 0 {
        CalcDecimal::ZERO
    } else {
        CalcDecimal::ERROR
    };

    EvalOutcome {
        value,
        repeat_binary: last_top_bin,
    }
}

const fn error_outcome() -> EvalOutcome {
    EvalOutcome {
        value: CalcDecimal::ERROR,
        repeat_binary: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decimal::FormatOptions;

    fn eval_tokens(tokens: &[Token], angle: AngleUnit) -> EvalOutcome {
        let mut expr = ExprBuf::with_capacity();
        expr.replace_from_slice(tokens);
        expr.evaluate(angle)
    }

    fn digits(s: &str) -> Vec<Token> {
        s.bytes()
            .map(|b| match b {
                b'.' => Token::Dot,
                b'0'..=b'9' => Token::Digit(b - b'0'),
                _ => panic!("unexpected byte {b}"),
            })
            .collect()
    }

    #[test]
    fn evaluates_all_reference_expressions_from_videos_and_screenshot() {
        // 200 + 15% = 230
        let mut t = digits("200");
        t.push(Token::Bin(BinaryOp::Add));
        t.extend(digits("15"));
        t.push(Token::Post(PostfixOp::Percent));
        assert_eq!(eval_tokens(&t, AngleUnit::Deg).value, CalcDecimal::from_i64(230));

        // 200 * 15% = 30
        let mut t = digits("200");
        t.push(Token::Bin(BinaryOp::Mul));
        t.extend(digits("15"));
        t.push(Token::Post(PostfixOp::Percent));
        assert_eq!(eval_tokens(&t, AngleUnit::Deg).value, CalcDecimal::from_i64(30));

        // 200 - 15% = 170
        let mut t = digits("200");
        t.push(Token::Bin(BinaryOp::Sub));
        t.extend(digits("15"));
        t.push(Token::Post(PostfixOp::Percent));
        assert_eq!(eval_tokens(&t, AngleUnit::Deg).value, CalcDecimal::from_i64(170));

        // √(144 (auto-closed) = 12
        let mut t = vec![Token::Fn(UnaryFn::Sqrt)];
        t.extend(digits("144"));
        assert_eq!(eval_tokens(&t, AngleUnit::Deg).value, CalcDecimal::from_i64(12));

        // ³√(27) = 3
        let mut t = vec![Token::Fn(UnaryFn::Cbrt)];
        t.extend(digits("27"));
        t.push(Token::RParen);
        assert_eq!(eval_tokens(&t, AngleUnit::Deg).value, CalcDecimal::from_i64(3));

        // 2¹⁰ = 1024 and display spans preserve superscript
        let mut t = vec![Token::Digit(2), Token::Bin(BinaryOp::Pow), Token::SupStart];
        t.extend(digits("10"));
        t.push(Token::SupEnd);
        let mut buf = ExprBuf::with_capacity();
        buf.replace_from_slice(&t);
        assert_eq!(buf.evaluate(AngleUnit::Deg).value, CalcDecimal::from_i64(1024));
        assert_eq!(
            buf.format_plain(Language::PtBr, true, &FnLabels::for_language(Language::PtBr)),
            "2¹⁰"
        );

        // 5! = 120
        let t = [Token::Digit(5), Token::Post(PostfixOp::Factorial)];
        assert_eq!(eval_tokens(&t, AngleUnit::Deg).value, CalcDecimal::from_i64(120));

        // sen(30) = 0,5
        let mut t = vec![Token::Fn(UnaryFn::Sin)];
        t.extend(digits("30"));
        assert_eq!(
            eval_tokens(&t, AngleUnit::Deg).value,
            CalcDecimal::parse_ascii("0.5").unwrap()
        );

        // π × 5² = 78,53981634
        let t = [
            Token::Const(ConstKind::Pi),
            Token::Bin(BinaryOp::Mul),
            Token::Digit(5),
            Token::Post(PostfixOp::Square),
        ];
        assert_eq!(
            eval_tokens(&t, AngleUnit::Deg)
                .value
                .format(FormatOptions::scientific(Language::PtBr, true, None))
                .unwrap(),
            "78,53981634"
        );

        // (12 + 8) × 3 = 60
        let mut t = vec![Token::LParen];
        t.extend(digits("12"));
        t.push(Token::Bin(BinaryOp::Add));
        t.push(Token::Digit(8));
        t.push(Token::RParen);
        t.push(Token::Bin(BinaryOp::Mul));
        t.push(Token::Digit(3));
        assert_eq!(eval_tokens(&t, AngleUnit::Deg).value, CalcDecimal::from_i64(60));
    }

    #[test]
    fn implicit_multiplication_and_trailing_op_and_repeat_info() {
        // 2π
        let t = [Token::Digit(2), Token::Const(ConstKind::Pi)];
        assert_eq!(
            eval_tokens(&t, AngleUnit::Deg).value,
            CalcDecimal::TWO * CalcDecimal::PI
        );

        // 200+ -> 400 with repeat (Add, 200)
        let mut t = digits("200");
        t.push(Token::Bin(BinaryOp::Add));
        let out = eval_tokens(&t, AngleUnit::Deg);
        assert_eq!(out.value, CalcDecimal::from_i64(400));
        assert_eq!(out.repeat_binary, Some((BinaryOp::Add, CalcDecimal::from_i64(200))));
    }
}
