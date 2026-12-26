//! Core interactive state machine for Mako Calculator (Basic expression editing, AC/C toggle,
//! result chaining, repeat `=`, smart `⌫`, 32-level Undo/Redo, memory register, and History).

use shell_core::Language;

use crate::convert::ConvertState;
use crate::decimal::{AngleUnit, CalcDecimal, DecimalKind, FormatOptions, NumberSeparators};
use crate::expr::{
    BinaryOp, ConstKind, DisplaySpan, ExprBuf, FnLabels, MAX_TOKENS, PostfixOp, Token, UnaryFn,
};
use crate::history::HistoryStore;
use crate::prefs::CalcMode;
use crate::programmer::ProgrammerState;

/// Circular capacity for expression Undo / Redo snapshots.
pub const MAX_UNDO_STEPS: usize = 32;
/// Fixed stack-allocated RPN stack depth (32 × 24 B = 768 B on stack, zero heap allocations).
pub const RPN_STACK_DEPTH: usize = 32;

/// Dependency-free `SplitMix64` PRNG for Scientific `Rand` (`[0, 1)`).
fn splitmix64_next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Compact snapshot stored on the Undo/Redo stacks.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ExprSnapshot {
    tokens: Vec<Token>,
    last_expr_display: Option<String>,
    last_result: Option<CalcDecimal>,
}

/// Complete view model for the primary + secondary display lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayState {
    /// Secondary muted expression line above the result (e.g. `"200+15%"`).
    pub secondary: Option<String>,
    /// Main line spans (supporting true superscript exponents like `2¹⁰`).
    pub primary_spans: Vec<DisplaySpan>,
    /// `Some(kind)` when showing a localized error (`Undefined` or `Error`).
    pub error: Option<DecimalKind>,
    /// True when the primary line displays an evaluated result rather than raw input.
    pub showing_result: bool,
}

/// Pure stateful calculator engine (zero OS/GPU/clock dependencies).
pub struct CalculatorEngine {
    pub expr: ExprBuf,
    pub last_expr_display: Option<String>,
    pub last_expr_tokens: Option<Vec<Token>>,
    pub last_result: Option<CalcDecimal>,
    repeat_binary: Option<(BinaryOp, CalcDecimal)>,
    undo_stack: Vec<ExprSnapshot>,
    redo_stack: Vec<ExprSnapshot>,
    pub memory: CalcDecimal,
    pub angle_unit: AngleUnit,
    pub mode: CalcMode,
    pub second_layer: bool,
    pub rpn_enabled: bool,
    rpn_stack: [CalcDecimal; RPN_STACK_DEPTH],
    rpn_editing: bool,
    rpn_lift_on_digit: bool,
    rng_state: u64,
    pub programmer: ProgrammerState,
    pub convert: ConvertState,
    pub history: HistoryStore,
}

impl Default for CalculatorEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl CalculatorEngine {
    pub fn new() -> Self {
        Self {
            expr: ExprBuf::with_capacity(),
            last_expr_display: None,
            last_expr_tokens: None,
            last_result: None,
            repeat_binary: None,
            undo_stack: Vec::with_capacity(MAX_UNDO_STEPS),
            redo_stack: Vec::with_capacity(MAX_UNDO_STEPS),
            memory: CalcDecimal::ZERO,
            angle_unit: AngleUnit::Deg,
            mode: CalcMode::Basic,
            second_layer: false,
            rpn_enabled: false,
            rpn_stack: [CalcDecimal::ZERO; RPN_STACK_DEPTH],
            rpn_editing: false,
            rpn_lift_on_digit: false,
            rng_state: 0xD1B5_4A32_D192_ED03,
            programmer: ProgrammerState::new(),
            convert: ConvertState::new(),
            history: HistoryStore::default(),
        }
    }

    /// Seeds the internal `SplitMix64` generator used by `Rand` (e.g. from startup timestamp).
    pub fn seed_rng(&mut self, seed: u64) {
        self.rng_state = if seed == 0 { 0x9E37_79B9_7F4A_7C15 } else { seed };
    }

    /// Generates a uniform pseudo-random decimal in `[0, 1)` and inserts it into input or RPN `X`.
    pub fn input_random(&mut self) -> CalcDecimal {
        let bits = splitmix64_next(&mut self.rng_state) >> 11;
        let unit = (bits as f64) / ((1u64 << 53) as f64);
        let value = CalcDecimal::from_f64(unit);
        self.push_undo();
        if self.rpn_enabled {
            self.rpn_push_value(value);
        } else {
            self.last_result = None;
            self.last_expr_display = None;
            self.last_expr_tokens = None;
            self.expr.set_from_decimal(value);
        }
        value
    }

    /// Toggles the `2nd` Scientific secondary key layer.
    pub fn toggle_second_layer(&mut self) {
        self.second_layer = !self.second_layer;
    }

    /// Sets the `2nd` Scientific layer explicitly (e.g. while `Shift` is held).
    pub fn set_second_layer(&mut self, active: bool) {
        self.second_layer = active;
    }

    /// Switches angular mode between Degrees (`Deg`) and Radians (`Rad`).
    pub fn toggle_angle_unit(&mut self) {
        self.angle_unit = match self.angle_unit {
            AngleUnit::Deg => AngleUnit::Rad,
            AngleUnit::Rad => AngleUnit::Deg,
        };
    }

    /// `mc`: clears memory register to `0`.
    pub fn memory_clear(&mut self) {
        self.memory = CalcDecimal::ZERO;
    }

    /// `m+`: adds current displayed value to memory register.
    pub fn memory_add(&mut self) {
        let v = self.current_value();
        if v.is_finite() {
            self.memory = self.memory + v;
        }
    }

    /// `m-`: subtracts current displayed value from memory register.
    pub fn memory_sub(&mut self) {
        let v = self.current_value();
        if v.is_finite() {
            self.memory = self.memory - v;
        }
    }

    /// `mr`: recalls memory register into the active expression or RPN `X`.
    pub fn memory_recall(&mut self) {
        self.push_undo();
        if self.rpn_enabled {
            self.rpn_push_value(self.memory);
        } else {
            self.last_result = None;
            self.last_expr_display = None;
            self.last_expr_tokens = None;
            self.expr.set_from_decimal(self.memory);
        }
    }

    /// Enables or disables Reverse Polish Notation (RPN) stack mode.
    pub fn set_rpn_enabled(&mut self, enabled: bool) {
        if self.rpn_enabled == enabled {
            return;
        }
        let cur = self.current_value();
        self.rpn_enabled = enabled;
        self.rpn_editing = false;
        self.rpn_lift_on_digit = enabled;
        if enabled {
            self.rpn_stack = [CalcDecimal::ZERO; RPN_STACK_DEPTH];
            self.rpn_stack[0] = if cur.is_finite() { cur } else { CalcDecimal::ZERO };
            self.expr.clear();
            self.last_result = Some(self.rpn_stack[0]);
        } else {
            self.last_result = Some(self.rpn_stack[0]);
            self.expr.clear();
        }
    }

    /// Returns top three RPN registers as `(Z, Y, X)`.
    pub fn rpn_view(&self) -> (CalcDecimal, CalcDecimal, CalcDecimal) {
        (self.rpn_stack[2], self.rpn_stack[1], self.rpn_stack[0])
    }

    fn rpn_commit_editing(&mut self) {
        if self.rpn_editing {
            let v = self.expr.evaluate(self.angle_unit).value;
            self.rpn_stack[0] = v;
            self.expr.clear();
            self.rpn_editing = false;
        }
    }

    fn rpn_push_value(&mut self, value: CalcDecimal) {
        for i in (1..RPN_STACK_DEPTH).rev() {
            self.rpn_stack[i] = self.rpn_stack[i - 1];
        }
        self.rpn_stack[0] = value;
        self.rpn_editing = false;
        self.rpn_lift_on_digit = true;
        self.expr.clear();
        self.last_result = Some(value);
    }

    /// RPN `Enter`: commits input and duplicates `X` into `Y`, lifting the stack.
    /// Next digit replaces `X` without lifting again (authentic HP / macOS RPN semantics).
    pub fn rpn_enter(&mut self) {
        if !self.rpn_enabled {
            return;
        }
        self.rpn_commit_editing();
        let x = self.rpn_stack[0];
        self.rpn_push_value(x);
        self.rpn_lift_on_digit = false;
    }

    /// RPN `x↔y`: swaps `X` and `Y`.
    pub fn rpn_swap_xy(&mut self) {
        if !self.rpn_enabled {
            return;
        }
        self.rpn_commit_editing();
        self.rpn_stack.swap(0, 1);
        self.last_result = Some(self.rpn_stack[0]);
    }

    /// RPN `R↓`: rolls stack downward (`Y → X`, `Z → Y`, ..., `X → top`).
    pub fn rpn_roll_down(&mut self) {
        if !self.rpn_enabled {
            return;
        }
        self.rpn_commit_editing();
        let bottom = self.rpn_stack[0];
        for i in 0..RPN_STACK_DEPTH - 1 {
            self.rpn_stack[i] = self.rpn_stack[i + 1];
        }
        self.rpn_stack[RPN_STACK_DEPTH - 1] = bottom;
        self.last_result = Some(self.rpn_stack[0]);
    }

    /// RPN `Drop`: discards `X`, pulling `Y → X`, `Z → Y`, etc.
    pub fn rpn_drop(&mut self) {
        if !self.rpn_enabled {
            return;
        }
        self.rpn_editing = false;
        self.expr.clear();
        for i in 0..RPN_STACK_DEPTH - 1 {
            self.rpn_stack[i] = self.rpn_stack[i + 1];
        }
        self.rpn_stack[RPN_STACK_DEPTH - 1] = CalcDecimal::ZERO;
        self.last_result = Some(self.rpn_stack[0]);
    }

    /// True when the clear button must display `AC` (at initial `0` or right after `=`/error).
    pub fn clear_button_is_ac(&self) -> bool {
        self.expr.is_empty() || self.last_result.is_some()
    }

    /// Currently pending binary operator (used to invert-highlight the orange button).
    pub fn pending_operator(&self) -> Option<BinaryOp> {
        if self.last_result.is_some() {
            None
        } else {
            self.expr.pending_binary_op()
        }
    }

    /// True when the memory register holds a non-zero value.
    pub fn has_memory(&self) -> bool {
        !self.memory.is_zero()
    }

    fn snapshot(&self) -> ExprSnapshot {
        ExprSnapshot {
            tokens: self.expr.tokens().to_vec(),
            last_expr_display: self.last_expr_display.clone(),
            last_result: self.last_result,
        }
    }

    fn push_undo(&mut self) {
        let snap = self.snapshot();
        if self.undo_stack.last() == Some(&snap) {
            return;
        }
        if self.undo_stack.len() >= MAX_UNDO_STEPS {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(snap);
        self.redo_stack.clear();
    }

    fn prepare_new_value_entry(&mut self) {
        if self.last_result.is_some() {
            self.expr.clear();
            self.last_expr_display = None;
            self.last_expr_tokens = None;
            self.last_result = None;
            self.repeat_binary = None;
        }
    }

    fn promote_result_for_chaining(&mut self) {
        if let Some(res) = self.last_result.take() {
            self.last_expr_display = None;
            self.last_expr_tokens = None;
            self.repeat_binary = None;
            if res.is_finite() {
                self.expr.set_from_decimal(res);
            } else {
                self.expr.clear();
            }
        }
    }

    pub fn input_digit(&mut self, digit: u8) {
        if digit > 9 {
            return;
        }
        self.push_undo();
        if self.rpn_enabled && !self.rpn_editing {
            if self.rpn_lift_on_digit {
                let x = self.rpn_stack[0];
                self.rpn_push_value(x);
            }
            self.expr.clear();
            self.rpn_editing = true;
            self.rpn_lift_on_digit = false;
            self.last_result = None;
        }
        self.prepare_new_value_entry();
        self.expr.strip_leading_zero_if_lone();
        let _ = self.expr.push(Token::Digit(digit));
    }

    pub fn input_decimal_point(&mut self) {
        self.push_undo();
        if self.rpn_enabled && !self.rpn_editing {
            if self.rpn_lift_on_digit {
                let x = self.rpn_stack[0];
                self.rpn_push_value(x);
            }
            self.expr.clear();
            self.rpn_editing = true;
            self.rpn_lift_on_digit = false;
            self.last_result = None;
        }
        self.prepare_new_value_entry();
        if self.expr.current_number_has_dot() {
            return;
        }
        if !matches!(self.expr.tokens().last(), Some(Token::Digit(_))) {
            let _ = self.expr.push(Token::Digit(0));
        }
        let _ = self.expr.push(Token::Dot);
    }

    pub fn input_constant(&mut self, c: ConstKind) {
        self.push_undo();
        if self.rpn_enabled {
            self.rpn_commit_editing();
            self.rpn_push_value(c.value());
            return;
        }
        self.prepare_new_value_entry();
        let _ = self.expr.push(Token::Const(c));
    }

    pub fn input_binary(&mut self, op: BinaryOp) {
        self.push_undo();
        if self.rpn_enabled {
            self.rpn_commit_editing();
            let rhs = self.rpn_stack[0];
            let lhs = self.rpn_stack[1];
            let res = op.apply(lhs, rhs);
            for i in 1..RPN_STACK_DEPTH - 1 {
                self.rpn_stack[i] = self.rpn_stack[i + 1];
            }
            self.rpn_stack[RPN_STACK_DEPTH - 1] = CalcDecimal::ZERO;
            self.rpn_stack[0] = res;
            self.rpn_lift_on_digit = true;
            self.last_result = Some(res);
            return;
        }
        self.promote_result_for_chaining();
        self.expr.close_superscript_if_open();
        if self.expr.is_empty() {
            let _ = self.expr.push(Token::Digit(0));
        } else if self.expr.ends_with_binop() {
            // Replace previous trailing operator cleanly (`5+` -> `5×`).
            let _ = self.expr.pop();
        }
        let _ = self.expr.push(Token::Bin(op));
        if op == BinaryOp::Pow {
            let _ = self.expr.push(Token::SupStart);
        }
    }

    pub fn input_unary(&mut self, f: UnaryFn) {
        self.push_undo();
        if self.rpn_enabled {
            self.rpn_commit_editing();
            self.rpn_stack[0] = f.apply(self.rpn_stack[0], self.angle_unit);
            self.last_result = Some(self.rpn_stack[0]);
            return;
        }
        if let Some(res) = self.last_result {
            if res.is_finite() {
                self.last_result = None;
                self.last_expr_display = None;
                self.last_expr_tokens = None;
                self.repeat_binary = None;
                let mut inner = ExprBuf::with_capacity();
                inner.set_from_decimal(res);
                self.expr.clear();
                let _ = self.expr.push(Token::Fn(f));
                for &tok in inner.tokens() {
                    let _ = self.expr.push(tok);
                }
                let _ = self.expr.push(Token::RParen);
                return;
            }
            self.prepare_new_value_entry();
        }
        let _ = self.expr.push(Token::Fn(f));
    }

    pub fn input_postfix(&mut self, p: PostfixOp) {
        self.push_undo();
        if self.rpn_enabled {
            self.rpn_commit_editing();
            let x = self.rpn_stack[0];
            self.rpn_stack[0] = match p {
                PostfixOp::Factorial => x.factorial(),
                PostfixOp::Square => x * x,
                PostfixOp::Cube => x * x * x,
                PostfixOp::Percent => x / CalcDecimal::from_i64(100),
            };
            self.last_result = Some(self.rpn_stack[0]);
            return;
        }
        self.promote_result_for_chaining();
        if self.expr.is_empty() {
            let _ = self.expr.push(Token::Digit(0));
        }
        if matches!(p, PostfixOp::Square | PostfixOp::Cube) {
            self.expr.close_superscript_if_open();
        }
        let _ = self.expr.push(Token::Post(p));
    }

    pub fn input_lparen(&mut self) {
        self.push_undo();
        self.prepare_new_value_entry();
        let _ = self.expr.push(Token::LParen);
    }

    pub fn input_rparen(&mut self) {
        self.push_undo();
        self.promote_result_for_chaining();
        self.expr.close_superscript_if_open();
        if self.expr.open_parens() > 0 {
            let _ = self.expr.push(Token::RParen);
        }
    }

    /// Toggles the sign of the current number/result cleanly (`+/−`).
    pub fn toggle_sign(&mut self) {
        self.push_undo();
        if let Some(res) = self.last_result {
            if res.is_finite() {
                let negated = res.negate();
                self.last_result = Some(negated);
            }
            return;
        }
        if self.expr.is_empty() {
            let _ = self.expr.push(Token::NegSign);
            return;
        }
        let tokens = self.expr.tokens().to_vec();
        // Find the start of the trailing numeric literal.
        let mut start = tokens.len();
        while start > 0 && matches!(tokens[start - 1], Token::Digit(_) | Token::Dot) {
            start -= 1;
        }
        if start > 0 && tokens[start - 1] == Token::NegSign {
            let mut next = tokens;
            next.remove(start - 1);
            // Unwrap auto-inserted `(-x)` when possible.
            if start >= 2
                && start < next.len()
                && next[start - 2] == Token::LParen
                && next.last() == Some(&Token::RParen)
            {
                next.remove(start - 2);
                next.pop();
            }
            self.expr.replace_from_slice(&next);
        } else if start == 0 {
            let mut next = Vec::with_capacity((tokens.len() + 1).min(MAX_TOKENS));
            next.push(Token::NegSign);
            next.extend_from_slice(&tokens);
            self.expr.replace_from_slice(&next);
        } else if matches!(tokens[start - 1], Token::Bin(_)) {
            let mut next = tokens;
            next.insert(start, Token::NegSign);
            self.expr.replace_from_slice(&next);
        } else {
            let mut next = tokens;
            next.push(Token::NegSign);
            self.expr.replace_from_slice(&next);
        }
    }

    /// Backspaces one token; right after `=`, reopens the evaluated expression for editing.
    pub fn backspace(&mut self) {
        self.push_undo();
        if self.last_result.is_some() {
            if let Some(prev) = self.last_expr_tokens.take() {
                self.expr.replace_from_slice(&prev);
            }
            self.last_result = None;
            self.last_expr_display = None;
            self.repeat_binary = None;
            return;
        }
        let _ = self.expr.pop();
    }

    /// `C` clears only the active expression, preserving memory and history.
    pub fn clear_entry(&mut self) {
        self.push_undo();
        if self.rpn_enabled {
            self.rpn_editing = false;
            self.rpn_lift_on_digit = false;
            self.expr.clear();
            self.rpn_stack[0] = CalcDecimal::ZERO;
            self.last_result = Some(CalcDecimal::ZERO);
            return;
        }
        self.expr.clear();
        self.last_result = None;
        self.last_expr_display = None;
        self.last_expr_tokens = None;
    }

    /// `AC` clears expression, result, pending error, and repeat-`=` state (keeps memory/history).
    pub fn clear_all(&mut self) {
        self.push_undo();
        if self.rpn_enabled {
            self.rpn_editing = false;
            self.rpn_lift_on_digit = false;
            self.rpn_stack = [CalcDecimal::ZERO; RPN_STACK_DEPTH];
            self.expr.clear();
            self.last_result = Some(CalcDecimal::ZERO);
            return;
        }
        self.expr.clear();
        self.last_result = None;
        self.last_expr_display = None;
        self.last_expr_tokens = None;
        self.repeat_binary = None;
    }

    /// Evaluates the expression (or repeats the last `(op, rhs)` if pressing `=` again).
    pub fn evaluate(
        &mut self,
        now_unix_s: i64,
        lang: Language,
        use_thousands: bool,
        labels: &FnLabels<'_>,
    ) -> CalcDecimal {
        if self.rpn_enabled {
            self.rpn_enter();
            return self.rpn_stack[0];
        }
        self.push_undo();
        // Repeated `=`: apply the last binary operation onto the current finite result.
        if let (Some(cur), Some((op, rhs))) = (self.last_result, self.repeat_binary)
            && cur.is_finite()
        {
            let res = op.apply(cur, rhs);
            let cur_fmt = cur
                .format(FormatOptions::basic(lang, use_thousands, None))
                .unwrap_or_default();
            let rhs_fmt = rhs
                .format(FormatOptions::basic(lang, use_thousands, None))
                .unwrap_or_default();
            let expr_str = format!("{cur_fmt}{}{rhs_fmt}", op.symbol());
            self.last_expr_display = Some(expr_str.clone());
            self.last_result = Some(res);
            self.history.push(now_unix_s, expr_str, Vec::new(), res, self.mode);
            return res;
        }

        if self.expr.is_empty() {
            self.last_result = Some(CalcDecimal::ZERO);
            return CalcDecimal::ZERO;
        }

        self.expr.close_superscript_if_open();
        let raw_tokens = self.expr.tokens().to_vec();
        let expr_str = self.expr.format_plain(lang, use_thousands, labels);
        let outcome = self.expr.evaluate(self.angle_unit);

        self.last_expr_display = Some(expr_str.clone());
        self.last_expr_tokens = Some(raw_tokens.clone());
        self.last_result = Some(outcome.value);
        self.repeat_binary = outcome.repeat_binary;
        if outcome.value.is_finite() {
            self.history
                .push(now_unix_s, expr_str, raw_tokens, outcome.value, self.mode);
        }
        outcome.value
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        let current = self.snapshot();
        if self.redo_stack.len() >= MAX_UNDO_STEPS {
            self.redo_stack.remove(0);
        }
        self.redo_stack.push(current);
        self.expr.replace_from_slice(&prev.tokens);
        self.last_expr_display = prev.last_expr_display;
        self.last_result = prev.last_result;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        let current = self.snapshot();
        if self.undo_stack.len() >= MAX_UNDO_STEPS {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(current);
        self.expr.replace_from_slice(&next.tokens);
        self.last_expr_display = next.last_expr_display;
        self.last_result = next.last_result;
        true
    }

    /// Restores a saved History entry verbatim into the active display.
    pub fn restore_history(&mut self, id: u64) -> bool {
        let Some(entry) = self.history.get(id).cloned() else {
            return false;
        };
        self.push_undo();
        let dec = entry.result_decimal();
        self.last_expr_display = Some(entry.expr_plain);
        self.last_expr_tokens = (!entry.tokens.is_empty()).then_some(entry.tokens);
        self.last_result = Some(dec);
        self.expr.clear();
        self.repeat_binary = None;
        true
    }

    /// Evaluates current input or returns the active finite result for memory / copy operations.
    pub fn current_value(&self) -> CalcDecimal {
        if let Some(res) = self.last_result {
            res
        } else {
            self.expr.evaluate(self.angle_unit).value
        }
    }

    /// Sanitizes and pastes a numeric/expression string from the clipboard.
    pub fn paste_text(&mut self, raw: &str, lang: Language) -> bool {
        let sep = NumberSeparators::for_language(lang);
        let mut tokens = Vec::with_capacity(MAX_TOKENS.min(raw.len()));
        for ch in raw.chars() {
            if tokens.len() >= MAX_TOKENS {
                break;
            }
            match ch {
                ' ' | '\u{00A0}' | '\u{202F}' | '_' => {}
                '0'..='9' => tokens.push(Token::Digit(ch as u8 - b'0')),
                c if c == sep.decimal => tokens.push(Token::Dot),
                c if c == sep.thousands => {}
                '.' | ',' => tokens.push(Token::Dot),
                '+' => tokens.push(Token::Bin(BinaryOp::Add)),
                '-' | '−' => {
                    if tokens.is_empty() || matches!(tokens.last(), Some(Token::LParen | Token::Bin(_))) {
                        tokens.push(Token::NegSign);
                    } else {
                        tokens.push(Token::Bin(BinaryOp::Sub));
                    }
                }
                '*' | '×' | '·' => tokens.push(Token::Bin(BinaryOp::Mul)),
                '/' | '÷' => tokens.push(Token::Bin(BinaryOp::Div)),
                '^' => tokens.push(Token::Bin(BinaryOp::Pow)),
                '%' => tokens.push(Token::Post(PostfixOp::Percent)),
                '!' => tokens.push(Token::Post(PostfixOp::Factorial)),
                '(' => tokens.push(Token::LParen),
                ')' => tokens.push(Token::RParen),
                'π' => tokens.push(Token::Const(ConstKind::Pi)),
                _ => return false,
            }
        }
        if tokens.is_empty() {
            return false;
        }
        self.push_undo();
        self.last_result = None;
        self.last_expr_display = None;
        self.last_expr_tokens = None;
        self.repeat_binary = None;
        self.expr.replace_from_slice(&tokens);
        true
    }

    /// Produces the display state formatted for the active mode and language.
    pub fn display_state(
        &self,
        lang: Language,
        use_thousands: bool,
        fixed_decimals: Option<u8>,
        labels: &FnLabels<'_>,
    ) -> DisplayState {
        if let Some(res) = self.last_result {
            if !res.is_finite() {
                return DisplayState {
                    secondary: self.last_expr_display.clone(),
                    primary_spans: Vec::new(),
                    error: Some(res.kind()),
                    showing_result: true,
                };
            }
            let opts = match self.mode {
                CalcMode::Scientific => FormatOptions::scientific(lang, use_thousands, fixed_decimals),
                _ => FormatOptions::basic(lang, use_thousands, fixed_decimals),
            };
            let text = res.format(opts).unwrap_or_else(|| "0".to_string());
            return DisplayState {
                secondary: self.last_expr_display.clone(),
                primary_spans: vec![DisplaySpan {
                    text,
                    superscript: false,
                }],
                error: None,
                showing_result: true,
            };
        }
        DisplayState {
            secondary: None,
            primary_spans: self.expr.format_spans(lang, use_thousands, labels),
            error: None,
            showing_result: false,
        }
    }

    /// Plain copyable text representing the active result (or current expression).
    pub fn copy_result_text(
        &self,
        lang: Language,
        use_thousands: bool,
        fixed_decimals: Option<u8>,
        labels: &FnLabels<'_>,
    ) -> String {
        let state = self.display_state(lang, use_thousands, fixed_decimals, labels);
        state.primary_spans.into_iter().map(|s| s.text).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ac_c_toggle_chaining_repeat_equals_and_backspace_reopen() {
        let labels = FnLabels::for_language(Language::PtBr);
        let mut eng = CalculatorEngine::new();
        assert!(eng.clear_button_is_ac());

        // 200 + 15% = 230
        eng.input_digit(2);
        eng.input_digit(0);
        eng.input_digit(0);
        assert!(!eng.clear_button_is_ac());
        eng.input_binary(BinaryOp::Add);
        eng.input_digit(1);
        eng.input_digit(5);
        eng.input_postfix(PostfixOp::Percent);
        assert_eq!(eng.evaluate(1000, Language::PtBr, true, &labels), CalcDecimal::from_i64(230));
        assert!(eng.clear_button_is_ac());
        assert_eq!(eng.history.len(), 1);
        assert_eq!(eng.history.entries()[0].expr_plain, "200+15%");

        // Chaining: × 3 = 690
        eng.input_binary(BinaryOp::Mul);
        eng.input_digit(3);
        assert_eq!(eng.evaluate(1005, Language::PtBr, true, &labels), CalcDecimal::from_i64(690));

        // Repeat `=` reapplies × 3 -> 2070
        assert_eq!(eng.evaluate(1010, Language::PtBr, true, &labels), CalcDecimal::from_i64(2070));

        // Backspace right after `=` reopens the evaluated expression
        eng.backspace();
        let state = eng.display_state(Language::PtBr, true, None, &labels);
        assert!(!state.showing_result);
        assert_eq!(state.primary_spans[0].text, "230×3");
    }

    #[test]
    fn undo_redo_paste_and_history_restore() {
        let labels = FnLabels::for_language(Language::PtBr);
        let mut eng = CalculatorEngine::new();
        assert!(eng.paste_text("2.590+149,90", Language::PtBr));
        let res = eng.evaluate(100, Language::PtBr, true, &labels);
        assert_eq!(res, CalcDecimal::parse_ascii("2739.9").unwrap());

        eng.clear_all();
        assert_eq!(eng.current_value(), CalcDecimal::ZERO);
        assert!(eng.undo());
        assert_eq!(eng.current_value(), CalcDecimal::parse_ascii("2739.9").unwrap());
        assert!(eng.redo());
        assert_eq!(eng.current_value(), CalcDecimal::ZERO);

        let id = eng.history.entries()[0].id;
        assert!(eng.restore_history(id));
        assert_eq!(eng.current_value(), CalcDecimal::parse_ascii("2739.9").unwrap());
    }

    #[test]
    fn preserves_30_digit_literal_verbatim_across_mode_switches() {
        let labels = FnLabels::for_language(Language::PtBr);
        let mut eng = CalculatorEngine::new();
        for ch in "123456789012345678901234567890".bytes() {
            eng.input_digit(ch - b'0');
        }
        assert_eq!(
            eng.copy_result_text(Language::PtBr, true, None, &labels),
            "123.456.789.012.345.678.901.234.567.890"
        );
        eng.mode = CalcMode::Scientific;
        assert_eq!(
            eng.copy_result_text(Language::PtBr, true, None, &labels),
            "123.456.789.012.345.678.901.234.567.890"
        );
        eng.mode = CalcMode::Basic;
        assert_eq!(
            eng.copy_result_text(Language::PtBr, true, None, &labels),
            "123.456.789.012.345.678.901.234.567.890"
        );
    }

    #[test]
    fn scientific_memory_second_layer_rand_and_rpn_stack() {
        let labels = FnLabels::for_language(Language::PtBr);
        let mut eng = CalculatorEngine::new();
        eng.mode = CalcMode::Scientific;

        // Memory: m+ (10), m+ (5), m- (3), mr -> 12, mc -> 0
        eng.input_digit(1);
        eng.input_digit(0);
        eng.memory_add();
        assert!(eng.has_memory());
        eng.clear_all();
        eng.input_digit(5);
        eng.memory_add();
        eng.clear_all();
        eng.input_digit(3);
        eng.memory_sub();
        eng.clear_all();
        eng.memory_recall();
        assert_eq!(eng.current_value(), CalcDecimal::from_i64(12));
        eng.memory_clear();
        assert!(!eng.has_memory());

        // Rand in [0, 1)
        eng.seed_rng(42);
        let r = eng.input_random().to_f64();
        assert!((0.0..1.0).contains(&r), "rand={r}");

        // 2nd layer & inverse/log ops
        eng.toggle_second_layer();
        assert!(eng.second_layer);
        eng.clear_all();
        eng.input_unary(UnaryFn::Pow2);
        eng.input_digit(3);
        assert_eq!(eng.evaluate(100, Language::PtBr, true, &labels), CalcDecimal::from_i64(8));

        eng.clear_all();
        eng.input_digit(8);
        eng.input_binary(BinaryOp::LogBase);
        eng.input_digit(2);
        assert_eq!(eng.evaluate(101, Language::PtBr, true, &labels), CalcDecimal::from_i64(3));

        // RPN stack: 3 Enter 4 + => 7; 2 Enter 10 Swap => 2, 10; Roll down & Drop
        eng.set_rpn_enabled(true);
        eng.clear_all();
        eng.input_digit(3);
        eng.rpn_enter();
        eng.input_digit(4);
        eng.input_binary(BinaryOp::Add);
        assert_eq!(eng.rpn_view().2, CalcDecimal::from_i64(7));
        eng.input_digit(2);
        eng.rpn_enter();
        eng.input_digit(9);
        eng.rpn_swap_xy();
        assert_eq!(eng.rpn_view().2, CalcDecimal::from_i64(2));
        assert_eq!(eng.rpn_view().1, CalcDecimal::from_i64(9));
        eng.rpn_roll_down();
        assert_eq!(eng.rpn_view().2, CalcDecimal::from_i64(9));
        eng.rpn_drop();
        assert_eq!(eng.rpn_view().2, CalcDecimal::from_i64(7));
    }
}
