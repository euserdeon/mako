//! Pure Programmer-mode engine for Mako Calculator (`Hex`/`Dec`/`Oct`/`Bin`,
//! `8`/`16`/`32`/`64-bit`, Signed C2 / Unsigned, interactive bits, bitwise/endianness ops,
//! parenthesized expression stack, and ASCII/Unicode decoding).
//!
//! Zero OS dependencies, zero unsafe code, and bounded fixed-stack evaluation.

use shell_core::Language;

use crate::decimal::{NumberSeparators, group_integer_digits};
use crate::prefs::{CharView, ProgBase, WordSize};

/// Maximum depth of the Programmer expression operator/value stacks.
pub const MAX_PROG_STACK: usize = 16;

/// Binary operators supported inside Programmer mode (with C-like precedence).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProgOp {
    Or,
    Nor,
    Xor,
    And,
    ShiftLeft,
    ShiftRight,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
}

impl ProgOp {
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Or => "OR",
            Self::Nor => "NOR",
            Self::Xor => "XOR",
            Self::And => "AND",
            Self::ShiftLeft => "X<<Y",
            Self::ShiftRight => "X>>Y",
            Self::Add => "+",
            Self::Sub => "−",
            Self::Mul => "×",
            Self::Div => "÷",
            Self::Mod => "mod",
        }
    }

    /// Standard C/macOS Programmer precedence (higher binds tighter).
    const fn precedence(self) -> u8 {
        match self {
            Self::Or | Self::Nor => 1,
            Self::Xor => 2,
            Self::And => 3,
            Self::ShiftLeft | Self::ShiftRight => 4,
            Self::Add | Self::Sub => 5,
            Self::Mul | Self::Div | Self::Mod => 6,
        }
    }

    fn apply(self, lhs: u64, rhs: u64, word: WordSize, signed: bool) -> Option<u64> {
        let mask = word.mask();
        let bits = word.bits();
        let a = lhs & mask;
        let b = rhs & mask;
        let raw = match self {
            Self::Or => a | b,
            Self::Nor => !(a | b),
            Self::Xor => a ^ b,
            Self::And => a & b,
            Self::ShiftLeft => {
                if b >= u64::from(bits) {
                    0
                } else {
                    a.wrapping_shl(b as u32)
                }
            }
            Self::ShiftRight => {
                if signed {
                    let sa = sign_extend(a, bits);
                    if b >= u64::from(bits) {
                        if sa < 0 { mask } else { 0 }
                    } else {
                        (sa >> b) as u64
                    }
                } else if b >= u64::from(bits) {
                    0
                } else {
                    a.wrapping_shr(b as u32)
                }
            }
            Self::Add => a.wrapping_add(b),
            Self::Sub => a.wrapping_sub(b),
            Self::Mul => a.wrapping_mul(b),
            Self::Div => {
                if b == 0 {
                    return None;
                }
                if signed {
                    let sa = sign_extend(a, bits);
                    let sb = sign_extend(b, bits);
                    let min = -(1i128 << (bits - 1));
                    if sa == min && sb == -1 {
                        return None;
                    }
                    let q = sa.checked_div(sb)?;
                    q as u64
                } else {
                    a / b
                }
            }
            Self::Mod => {
                if b == 0 {
                    return None;
                }
                if signed {
                    let sa = sign_extend(a, bits);
                    let sb = sign_extend(b, bits);
                    let r = sa.checked_rem(sb)?;
                    r as u64
                } else {
                    a % b
                }
            }
        };
        Some(raw & mask)
    }
}

/// Decoded ASCII or Unicode representation for the current Programmer value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharPreview {
    /// Either a single printable glyph (`"A"`, `"π"`) or a control mnemonic (`"LF"`, `"ESC"`).
    pub text: String,
    /// True when `text` is a control mnemonic rather than a printable character.
    pub is_control: bool,
    /// Numeric code point displayed alongside the preview (e.g. `0x0041`).
    pub codepoint: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingOp {
    Op(ProgOp),
    LParen,
}

/// Complete state of Calculator's Programmer mode (stack-allocated, zero heap churn per op).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgrammerState {
    pub value: u64,
    pub base: ProgBase,
    pub word_size: WordSize,
    pub signed: bool,
    pub char_view: CharView,
    pub show_binary: bool,
    pub error: bool,
    editing: bool,
    neg_entry: bool,
    val_stack: [u64; MAX_PROG_STACK],
    val_len: usize,
    op_stack: [PendingOp; MAX_PROG_STACK],
    op_len: usize,
    repeat_op: Option<(ProgOp, u64)>,
}

impl Default for ProgrammerState {
    fn default() -> Self {
        Self::new()
    }
}

impl ProgrammerState {
    pub const fn new() -> Self {
        Self {
            value: 0,
            base: ProgBase::Dec,
            word_size: WordSize::W64,
            signed: true,
            char_view: CharView::Off,
            show_binary: false,
            error: false,
            editing: false,
            neg_entry: false,
            val_stack: [0; MAX_PROG_STACK],
            val_len: 0,
            op_stack: [PendingOp::LParen; MAX_PROG_STACK],
            op_len: 0,
            repeat_op: None,
        }
    }

    pub const fn radix(base: ProgBase) -> u64 {
        match base {
            ProgBase::Hex => 16,
            ProgBase::Dec => 10,
            ProgBase::Oct => 8,
            ProgBase::Bin => 2,
        }
    }

    /// True if digit `0..=15` is valid in the currently selected numeric base.
    pub const fn digit_allowed(&self, digit: u8) -> bool {
        (digit as u64) < Self::radix(self.base)
    }

    /// True when the clear button must show `AC` instead of `C`.
    pub const fn clear_button_is_ac(&self) -> bool {
        !self.editing && self.value == 0 && self.op_len == 0 && !self.error
    }

    /// Currently active pending binary operator (if top of op stack is a binary op).
    pub fn pending_operator(&self) -> Option<ProgOp> {
        if self.editing {
            return None;
        }
        match self.op_stack.get(self.op_len.checked_sub(1)?) {
            Some(PendingOp::Op(op)) => Some(*op),
            _ => None,
        }
    }

    /// Number of currently open parentheses.
    pub fn open_parens(&self) -> usize {
        self.op_stack[..self.op_len]
            .iter()
            .filter(|&&op| op == PendingOp::LParen)
            .count()
    }

    /// Changes numeric base (`Hex`/`Dec`/`Oct`/`Bin`), converting the displayed value instantly.
    pub fn set_base(&mut self, base: ProgBase) {
        self.base = base;
        self.editing = false;
        self.neg_entry = false;
    }

    /// Changes word width (`8`/`16`/`32`/`64-bit`) and masks the active value to fit.
    pub fn set_word_size(&mut self, size: WordSize) {
        self.word_size = size;
        self.value &= size.mask();
        for v in &mut self.val_stack[..self.val_len] {
            *v &= size.mask();
        }
        self.editing = false;
        self.error = false;
    }

    /// Cycles word width `64 -> 32 -> 16 -> 8 -> 64`.
    pub fn cycle_word_size(&mut self) {
        self.set_word_size(self.word_size.next());
    }

    /// Switches between Two's Complement (`Signed`) and `Unsigned` interpretation.
    pub fn set_signed(&mut self, signed: bool) {
        self.signed = signed;
        self.neg_entry = false;
    }

    /// Cycles character preview view `Off -> Ascii -> Unicode -> Off`.
    pub fn cycle_char_view(&mut self) {
        self.char_view = match self.char_view {
            CharView::Off => CharView::Ascii,
            CharView::Ascii => CharView::Unicode,
            CharView::Unicode => CharView::Off,
        };
    }

    /// Sets the active value directly (clamped to `word_size.mask()`).
    pub fn set_value(&mut self, raw: u64) {
        self.value = raw & self.word_size.mask();
        self.error = false;
        self.editing = false;
        self.neg_entry = false;
    }

    /// Clears only the current entry (`C`), or resets everything if already at `0`.
    pub fn clear_entry(&mut self) {
        if self.error || (self.value == 0 && !self.editing) {
            self.clear_all();
        } else {
            self.value = 0;
            self.editing = false;
            self.neg_entry = false;
        }
    }

    /// Full reset (`AC`): clears value, error, and pending expression stacks.
    pub fn clear_all(&mut self) {
        self.value = 0;
        self.error = false;
        self.editing = false;
        self.neg_entry = false;
        self.val_len = 0;
        self.op_len = 0;
        self.repeat_op = None;
    }

    /// Appends one digit (`0..=15`) in the current base if allowed and within `word_size`.
    pub fn input_digit(&mut self, digit: u8) {
        if !self.digit_allowed(digit) {
            return;
        }
        if self.error {
            self.clear_all();
        }
        let radix = Self::radix(self.base);
        let mask = self.word_size.mask();
        if !self.editing {
            self.value = (u64::from(digit)) & mask;
            self.editing = true;
            self.neg_entry = false;
            return;
        }
        if self.neg_entry && self.signed && self.base == ProgBase::Dec {
            let bits = self.word_size.bits();
            let cur = sign_extend(self.value & mask, bits);
            let min = -(1i128 << (bits - 1));
            if let Some(next) = cur.checked_mul(10).and_then(|v| v.checked_sub(i128::from(digit)))
                && next >= min
            {
                self.value = (next as u64) & mask;
            }
            return;
        }
        let max_val = if self.signed && self.base == ProgBase::Dec {
            (1u64 << (self.word_size.bits() - 1)) - 1
        } else {
            mask
        };
        if let Some(next) = self.value.checked_mul(radix).and_then(|v| v.checked_add(u64::from(digit)))
            && next <= max_val
        {
            self.value = next & mask;
        }
    }

    /// Removes the last entered digit (`⌫`) in the current base.
    pub fn backspace(&mut self) {
        if self.error {
            self.clear_all();
            return;
        }
        let radix = Self::radix(self.base);
        let mask = self.word_size.mask();
        if self.signed && self.base == ProgBase::Dec {
            let bits = self.word_size.bits();
            let sv = sign_extend(self.value & mask, bits);
            self.value = ((sv / 10) as u64) & mask;
            if self.value == 0 {
                self.neg_entry = false;
            }
        } else {
            self.value = (self.value & mask) / radix;
        }
        self.editing = self.value != 0;
    }

    /// Toggles a single bit `0..63` when inside the active `word_size`.
    pub fn toggle_bit(&mut self, bit: u8) {
        if (bit as u32) >= self.word_size.bits() {
            return;
        }
        if self.error {
            self.clear_all();
        }
        self.value = (self.value ^ (1u64 << bit)) & self.word_size.mask();
        self.editing = false;
    }

    /// Reads bit `bit` (`0..63`) masked to the active `word_size`.
    pub const fn bit(&self, bit: u8) -> bool {
        if (bit as u32) >= self.word_size.bits() {
            return false;
        }
        ((self.value & self.word_size.mask()) >> bit) & 1 == 1
    }

    /// Bitwise `NOT` (`~`) masked to `word_size`.
    pub fn op_not(&mut self) {
        if self.error {
            return;
        }
        self.value = (!self.value) & self.word_size.mask();
        self.editing = false;
    }

    /// One's complement (`1's`) — identical to bitwise NOT within `word_size`.
    pub fn op_ones_complement(&mut self) {
        self.op_not();
    }

    /// Two's complement (`2's`): `(!x + 1) & mask`.
    pub fn op_twos_complement(&mut self) {
        if self.error {
            return;
        }
        self.value = (!self.value).wrapping_add(1) & self.word_size.mask();
        self.editing = false;
    }

    /// Toggles sign in Signed mode (`2's` complement); ignored in Unsigned mode.
    pub fn toggle_sign(&mut self) {
        if !self.signed || self.error {
            return;
        }
        if self.value == 0 {
            self.neg_entry = !self.neg_entry;
            return;
        }
        self.op_twos_complement();
    }

    /// Shifts left by 1 bit (`<<`), masked to `word_size`.
    pub fn op_shift_left_1(&mut self) {
        if self.error {
            return;
        }
        self.value = self.value.wrapping_shl(1) & self.word_size.mask();
        self.editing = false;
    }

    /// Shifts right by 1 bit (`>>`): arithmetic sign-extending when `signed`, logical otherwise.
    pub fn op_shift_right_1(&mut self) {
        if self.error {
            return;
        }
        let mask = self.word_size.mask();
        let bits = self.word_size.bits();
        self.value = if self.signed {
            (sign_extend(self.value & mask, bits) >> 1) as u64 & mask
        } else {
            (self.value & mask) >> 1
        };
        self.editing = false;
    }

    /// Rotates left by 1 bit (`RoL`) strictly within `word_size`.
    pub fn op_rotate_left(&mut self) {
        if self.error {
            return;
        }
        let bits = self.word_size.bits();
        let mask = self.word_size.mask();
        let v = self.value & mask;
        self.value = ((v << 1) | (v >> (bits - 1))) & mask;
        self.editing = false;
    }

    /// Rotates right by 1 bit (`RoR`) strictly within `word_size`.
    pub fn op_rotate_right(&mut self) {
        if self.error {
            return;
        }
        let bits = self.word_size.bits();
        let mask = self.word_size.mask();
        let v = self.value & mask;
        self.value = ((v >> 1) | (v << (bits - 1))) & mask;
        self.editing = false;
    }

    /// Swaps byte order (`Byte Flip`) across the active `word_size` (e.g. `0x3344 -> 0x4433`).
    pub fn op_byte_flip(&mut self) {
        if self.error {
            return;
        }
        let v = self.value & self.word_size.mask();
        self.value = match self.word_size {
            WordSize::W8 => v,
            WordSize::W16 => u64::from((v as u16).swap_bytes()),
            WordSize::W32 => u64::from((v as u32).swap_bytes()),
            WordSize::W64 => v.swap_bytes(),
        };
        self.editing = false;
    }

    /// Swaps 16-bit word order (`Word Flip`, e.g. `0x12345678 -> 0x56781234`).
    pub fn op_word_flip(&mut self) {
        if self.error {
            return;
        }
        let v = self.value & self.word_size.mask();
        self.value = match self.word_size {
            WordSize::W8 | WordSize::W16 => v,
            WordSize::W32 => ((v & 0xFFFF) << 16) | ((v >> 16) & 0xFFFF),
            WordSize::W64 => {
                ((v & 0xFFFF) << 48)
                    | (((v >> 16) & 0xFFFF) << 32)
                    | (((v >> 32) & 0xFFFF) << 16)
                    | ((v >> 48) & 0xFFFF)
            }
        };
        self.editing = false;
    }

    /// Appends one `0xFF` byte (`(x << 8) | 0xFF`) masked to `word_size`.
    pub fn op_append_ff(&mut self) {
        if self.error {
            return;
        }
        self.value = ((self.value << 8) | 0xFF) & self.word_size.mask();
        self.editing = true;
    }

    /// Appends one `0x00` byte (`x << 8`) masked to `word_size`.
    pub fn op_append_00(&mut self) {
        if self.error {
            return;
        }
        self.value = (self.value << 8) & self.word_size.mask();
        self.editing = true;
    }

    /// Opens a parenthesized sub-expression `(`.
    pub fn input_lparen(&mut self) {
        if self.error || self.op_len >= MAX_PROG_STACK {
            return;
        }
        self.op_stack[self.op_len] = PendingOp::LParen;
        self.op_len += 1;
        self.editing = false;
    }

    /// Closes the innermost parenthesized sub-expression `)` and reduces its result.
    pub fn input_rparen(&mut self) {
        if self.error || self.open_parens() == 0 {
            return;
        }
        if !self.push_val(self.value) {
            return;
        }
        while self.op_len > 0 {
            let top = self.op_stack[self.op_len - 1];
            self.op_len -= 1;
            match top {
                PendingOp::LParen => break,
                PendingOp::Op(op) => {
                    if !self.reduce_one(op) {
                        return;
                    }
                }
            }
        }
        if self.val_len > 0 {
            self.val_len -= 1;
            self.value = self.val_stack[self.val_len];
        }
        self.editing = false;
    }

    /// Pushes a binary operator (`+`, `-`, `*`, `/`, `mod`, `AND`, `OR`, `NOR`, `XOR`, `X<<Y`, `X>>Y`).
    pub fn input_binary(&mut self, op: ProgOp) {
        if self.error {
            return;
        }
        // Replace trailing operator when user taps a different operator without entering a new operand.
        if !self.editing
            && self.op_len > 0
            && matches!(self.op_stack[self.op_len - 1], PendingOp::Op(_))
        {
            self.op_stack[self.op_len - 1] = PendingOp::Op(op);
            return;
        }
        if !self.push_val(self.value) {
            return;
        }
        while self.op_len > 0 {
            if let PendingOp::Op(prev) = self.op_stack[self.op_len - 1]
                && prev.precedence() >= op.precedence()
            {
                self.op_len -= 1;
                if !self.reduce_one(prev) {
                    return;
                }
                continue;
            }
            break;
        }
        if self.op_len < MAX_PROG_STACK {
            self.op_stack[self.op_len] = PendingOp::Op(op);
            self.op_len += 1;
        }
        if self.val_len > 0 {
            self.value = self.val_stack[self.val_len - 1];
        }
        self.editing = false;
        self.neg_entry = false;
    }

    /// Evaluates pending expression (`=`), auto-closing unmatched `(` and supporting repeat `=`.
    pub fn evaluate(&mut self) -> u64 {
        if self.error {
            return 0;
        }
        if self.op_len == 0 {
            if let Some((op, rhs)) = self.repeat_op {
                match op.apply(self.value, rhs, self.word_size, self.signed) {
                    Some(res) => self.value = res,
                    None => {
                        self.error = true;
                        self.value = 0;
                    }
                }
            }
            self.editing = false;
            return self.value;
        }
        let last_rhs = self.value;
        let last_op = self.op_stack[..self.op_len].iter().rev().find_map(|p| match *p {
            PendingOp::Op(op) => Some(op),
            PendingOp::LParen => None,
        });
        if !self.push_val(self.value) {
            return 0;
        }
        while self.op_len > 0 {
            self.op_len -= 1;
            if let PendingOp::Op(op) = self.op_stack[self.op_len]
                && !self.reduce_one(op)
            {
                return 0;
            }
        }
        if self.val_len > 0 {
            self.value = self.val_stack[self.val_len - 1];
            self.val_len = 0;
        }
        self.repeat_op = last_op.map(|op| (op, last_rhs));
        self.editing = false;
        self.neg_entry = false;
        self.value
    }

    fn push_val(&mut self, v: u64) -> bool {
        if self.val_len >= MAX_PROG_STACK {
            self.error = true;
            return false;
        }
        self.val_stack[self.val_len] = v & self.word_size.mask();
        self.val_len += 1;
        true
    }

    fn reduce_one(&mut self, op: ProgOp) -> bool {
        if self.val_len < 2 {
            return true;
        }
        let rhs = self.val_stack[self.val_len - 1];
        let lhs = self.val_stack[self.val_len - 2];
        match op.apply(lhs, rhs, self.word_size, self.signed) {
            Some(res) => {
                self.val_stack[self.val_len - 2] = res;
                self.val_len -= 1;
                true
            }
            None => {
                self.error = true;
                self.value = 0;
                self.val_len = 0;
                self.op_len = 0;
                false
            }
        }
    }

    /// Formats the active value in `base` (applying word mask, signed C2, and optional grouping).
    pub fn format_in_base(&self, base: ProgBase, lang: Language, grouping: bool) -> String {
        let mask = self.word_size.mask();
        let v = self.value & mask;
        match base {
            ProgBase::Hex => {
                let raw = format!("{v:X}");
                if grouping {
                    group_chunks_right(&raw, 4, ' ')
                } else {
                    raw
                }
            }
            ProgBase::Oct => {
                let raw = format!("{v:o}");
                if grouping {
                    group_chunks_right(&raw, 3, ' ')
                } else {
                    raw
                }
            }
            ProgBase::Bin => {
                let raw = format!("{v:b}");
                if grouping {
                    group_chunks_right(&raw, 4, ' ')
                } else {
                    raw
                }
            }
            ProgBase::Dec => {
                if self.signed {
                    let sv = sign_extend(v, self.word_size.bits());
                    let neg = sv < 0;
                    let digits = if neg { (-sv).to_string() } else { sv.to_string() };
                    let sep = NumberSeparators::for_language(lang).thousands;
                    let grouped = if grouping {
                        group_integer_digits(&digits, sep)
                    } else {
                        digits
                    };
                    if neg {
                        format!("−{grouped}")
                    } else {
                        grouped
                    }
                } else {
                    let digits = v.to_string();
                    if grouping {
                        group_integer_digits(&digits, NumberSeparators::for_language(lang).thousands)
                    } else {
                        digits
                    }
                }
            }
        }
    }

    /// Compact secondary expression preview (e.g. `"FF AND"` or `"("`).
    pub fn pending_expression_label(&self, lang: Language, grouping: bool) -> Option<String> {
        if self.op_len == 0 {
            return None;
        }
        let mut out = String::new();
        let mut vi = 0usize;
        for &p in &self.op_stack[..self.op_len] {
            match p {
                PendingOp::LParen => out.push('('),
                PendingOp::Op(op) => {
                    if vi < self.val_len {
                        let tmp = Self {
                            value: self.val_stack[vi],
                            word_size: self.word_size,
                            signed: self.signed,
                            ..Self::new()
                        };
                        out.push_str(&tmp.format_in_base(self.base, lang, grouping));
                        vi += 1;
                    }
                    out.push(' ');
                    out.push_str(op.symbol());
                    out.push(' ');
                }
            }
        }
        Some(out.trim_end().to_string())
    }

    /// Decodes the current value as ASCII or Unicode when `char_view != CharView::Off`.
    pub fn char_preview(&self) -> Option<CharPreview> {
        decode_char_view(self.value & self.word_size.mask(), self.char_view)
    }

    /// Parses and loads a pasted number honoring `0x`/`0b`/`0o` prefixes or current base.
    pub fn paste_text(&mut self, raw: &str) -> bool {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return false;
        }
        let (neg, body) = if let Some(rest) = trimmed.strip_prefix('-').or_else(|| trimmed.strip_prefix('−')) {
            (true, rest.trim())
        } else {
            (false, trimmed)
        };
        let (radix, digits) = if let Some(h) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
            (16, h)
        } else if let Some(b) = body.strip_prefix("0b").or_else(|| body.strip_prefix("0B")) {
            (2, b)
        } else if let Some(o) = body.strip_prefix("0o").or_else(|| body.strip_prefix("0O")) {
            (8, o)
        } else {
            (Self::radix(self.base), body)
        };
        let clean: String = digits
            .chars()
            .filter(|c| !matches!(c, ' ' | '_' | ',' | '.'))
            .collect();
        if clean.is_empty() {
            return false;
        }
        let Ok(mag) = u64::from_str_radix(&clean, radix as u32) else {
            return false;
        };
        let val = if neg { mag.wrapping_neg() } else { mag };
        self.set_value(val);
        true
    }
}

/// Sign-extends the lowest `bits` (`8 | 16 | 32 | 64`) of `raw` into `i128`.
pub const fn sign_extend(raw: u64, bits: u32) -> i128 {
    match bits {
        8 => (raw as u8 as i8) as i128,
        16 => (raw as u16 as i16) as i128,
        32 => (raw as u32 as i32) as i128,
        _ => (raw as i64) as i128,
    }
}

fn group_chunks_right(s: &str, chunk: usize, sep: char) -> String {
    let bytes = s.as_bytes();
    let len = bytes.len();
    if len <= chunk {
        return s.to_string();
    }
    let mut out = String::with_capacity(len + len / chunk);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (len - i).is_multiple_of(chunk) {
            out.push(sep);
        }
        out.push(b as char);
    }
    out
}

/// Safe ASCII / Unicode decoder mapping control bytes to standard mnemonics.
pub fn decode_char_view(value: u64, view: CharView) -> Option<CharPreview> {
    match view {
        CharView::Off => None,
        CharView::Ascii => {
            let byte = (value & 0xFF) as u8;
            if let Some(m) = ascii_control_mnemonic(byte) {
                Some(CharPreview {
                    text: m.to_string(),
                    is_control: true,
                    codepoint: u32::from(byte),
                })
            } else if (0x21..=0x7E).contains(&byte) {
                Some(CharPreview {
                    text: char::from(byte).to_string(),
                    is_control: false,
                    codepoint: u32::from(byte),
                })
            } else {
                Some(CharPreview {
                    text: "—".to_string(),
                    is_control: true,
                    codepoint: u32::from(byte),
                })
            }
        }
        CharView::Unicode => {
            let cp = u32::try_from(value).ok()?;
            if cp <= 0x7F
                && let Some(m) = ascii_control_mnemonic(cp as u8)
            {
                return Some(CharPreview {
                    text: m.to_string(),
                    is_control: true,
                    codepoint: cp,
                });
            }
            let ch = char::from_u32(cp)?;
            if ch.is_control() {
                return Some(CharPreview {
                    text: "CTRL".to_string(),
                    is_control: true,
                    codepoint: cp,
                });
            }
            Some(CharPreview {
                text: ch.to_string(),
                is_control: false,
                codepoint: cp,
            })
        }
    }
}

const fn ascii_control_mnemonic(byte: u8) -> Option<&'static str> {
    Some(match byte {
        0x00 => "NUL",
        0x01 => "SOH",
        0x02 => "STX",
        0x03 => "ETX",
        0x04 => "EOT",
        0x05 => "ENQ",
        0x06 => "ACK",
        0x07 => "BEL",
        0x08 => "BS",
        0x09 => "TAB",
        0x0A => "LF",
        0x0B => "VT",
        0x0C => "FF",
        0x0D => "CR",
        0x0E => "SO",
        0x0F => "SI",
        0x10 => "DLE",
        0x11 => "DC1",
        0x12 => "DC2",
        0x13 => "DC3",
        0x14 => "DC4",
        0x15 => "NAK",
        0x16 => "SYN",
        0x17 => "ETB",
        0x18 => "CAN",
        0x19 => "EM",
        0x1A => "SUB",
        0x1B => "ESC",
        0x1C => "FS",
        0x1D => "GS",
        0x1E => "RS",
        0x1F => "US",
        0x20 => "SP",
        0x7F => "DEL",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_conversion_and_digit_gating_match_active_radix() {
        let mut p = ProgrammerState::new();
        p.set_base(ProgBase::Hex);
        assert!(p.digit_allowed(0xF));
        p.input_digit(0xD);
        p.input_digit(0xE);
        p.input_digit(0xA);
        p.input_digit(0xD);
        assert_eq!(p.value, 0xDEAD);
        assert_eq!(p.format_in_base(ProgBase::Hex, Language::EnUs, true), "DEAD");
        assert_eq!(p.format_in_base(ProgBase::Dec, Language::EnUs, true), "57,005");
        assert_eq!(p.format_in_base(ProgBase::Oct, Language::EnUs, true), "157 255");
        assert_eq!(p.format_in_base(ProgBase::Bin, Language::EnUs, true), "1101 1110 1010 1101");

        p.set_base(ProgBase::Oct);
        assert!(!p.digit_allowed(8));
        assert!(!p.digit_allowed(0xA));
        p.input_digit(9);
        assert_eq!(p.value, 0xDEAD);

        p.set_base(ProgBase::Bin);
        assert!(!p.digit_allowed(2));
        assert!(p.digit_allowed(1));
    }

    #[test]
    fn word_sizes_signedness_overflow_and_shifts() {
        let mut p = ProgrammerState::new();
        p.set_word_size(WordSize::W8);
        p.set_signed(true);
        p.set_value(0xFF);
        assert_eq!(p.format_in_base(ProgBase::Dec, Language::EnUs, false), "−1");
        p.set_signed(false);
        assert_eq!(p.format_in_base(ProgBase::Dec, Language::EnUs, false), "255");

        // Wrapping add 255 + 2 in 8-bit unsigned == 1.
        p.input_binary(ProgOp::Add);
        p.input_digit(2);
        assert_eq!(p.evaluate(), 1);

        // Arithmetic right shift keeps sign bit in signed mode; logical clears it in unsigned.
        p.set_signed(true);
        p.set_value(0x80);
        p.op_shift_right_1();
        assert_eq!(p.value, 0xC0);
        p.set_signed(false);
        p.set_value(0x80);
        p.op_shift_right_1();
        assert_eq!(p.value, 0x40);

        // Oversized shift never panics.
        p.set_value(0x80);
        p.input_binary(ProgOp::ShiftLeft);
        p.set_value(64);
        assert_eq!(p.evaluate(), 0);

        // Signed MIN / -1 returns error instead of panicking.
        p.set_signed(true);
        p.set_value(0x80);
        p.input_binary(ProgOp::Div);
        p.set_value(0xFF);
        p.evaluate();
        assert!(p.error);
    }

    #[test]
    fn bitwise_rotations_complements_endianness_and_bit_toggle() {
        let mut p = ProgrammerState::new();
        p.set_word_size(WordSize::W16);
        p.set_value(0x3344);
        p.op_byte_flip();
        assert_eq!(p.value, 0x4433);

        p.set_word_size(WordSize::W32);
        p.set_value(0x1234_5678);
        p.op_word_flip();
        assert_eq!(p.value, 0x5678_1234);

        p.set_word_size(WordSize::W8);
        p.set_value(0x81);
        p.op_rotate_left();
        assert_eq!(p.value, 0x03);
        p.op_rotate_right();
        assert_eq!(p.value, 0x81);

        p.op_ones_complement();
        assert_eq!(p.value, 0x7E);
        p.set_value(1);
        p.op_twos_complement();
        assert_eq!(p.value, 0xFF);

        // Bits outside active word size are ignored.
        p.set_value(0);
        p.toggle_bit(3);
        assert_eq!(p.value, 0x08);
        p.toggle_bit(32);
        assert_eq!(p.value, 0x08);
        assert!(!p.bit(32));

        // FF / 00 quick append.
        p.set_word_size(WordSize::W32);
        p.set_value(0x12);
        p.op_append_ff();
        assert_eq!(p.value, 0x12FF);
        p.op_append_00();
        assert_eq!(p.value, 0x12_FF00);
    }

    #[test]
    fn parenthesized_precedence_and_ascii_unicode_decoder() {
        let mut p = ProgrammerState::new();
        p.set_base(ProgBase::Hex);
        // (0x0F OR 0xF0) AND 0x3C == 0x3C
        p.input_lparen();
        p.set_value(0x0F);
        p.input_binary(ProgOp::Or);
        p.set_value(0xF0);
        p.input_rparen();
        p.input_binary(ProgOp::And);
        p.set_value(0x3C);
        assert_eq!(p.evaluate(), 0x3C);

        // NOR: !(0x0F | 0x00) in W8 == 0xF0.
        p.set_word_size(WordSize::W8);
        p.set_value(0x0F);
        p.input_binary(ProgOp::Nor);
        p.set_value(0);
        assert_eq!(p.evaluate(), 0xF0);

        // ASCII & Unicode decoding.
        assert_eq!(
            decode_char_view(0x41, CharView::Ascii).unwrap(),
            CharPreview { text: "A".into(), is_control: false, codepoint: 0x41 }
        );
        assert_eq!(
            decode_char_view(0x0A, CharView::Ascii).unwrap(),
            CharPreview { text: "LF".into(), is_control: true, codepoint: 0x0A }
        );
        assert_eq!(
            decode_char_view(0x1B, CharView::Ascii).unwrap(),
            CharPreview { text: "ESC".into(), is_control: true, codepoint: 0x1B }
        );
        assert_eq!(
            decode_char_view(0x03C0, CharView::Unicode).unwrap(),
            CharPreview { text: "π".into(), is_control: false, codepoint: 0x03C0 }
        );
        assert!(decode_char_view(0xD800, CharView::Unicode).is_none());
    }

    #[test]
    fn paste_handles_hex_bin_oct_prefixes_and_grouping() {
        let mut p = ProgrammerState::new();
        assert!(p.paste_text("0xFF_00"));
        assert_eq!(p.value, 0xFF00);
        assert!(p.paste_text("0b1010 0101"));
        assert_eq!(p.value, 0xA5);
        assert!(p.paste_text("0o755"));
        assert_eq!(p.value, 0o755);
        assert!(!p.paste_text("xyz"));
    }
}
