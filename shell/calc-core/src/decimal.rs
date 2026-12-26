//! Stack-allocated 24-byte exact base-10 decimal (`CalcDecimal`) with 34 significant digits.
//!
//! Avoids IEEE 754 binary floating-point rounding drift (`2590 + 149.90 == 2739.9` exact) and
//! preserves 30-digit integer literals verbatim across Basic and Scientific modes with zero heap
//! allocations per operation.

use core::cmp::Ordering;
use core::fmt;

use core::ops::{Add, Div, Mul, Sub};
use shell_core::Language;

/// Maximum exact decimal significant digits maintained across arithmetic (`Decimal128`-class).
pub const MAX_SIG_DIGITS: usize = 34;
/// Minimum allowed base-10 exponent (`10^-999`).
pub const MIN_EXP: i32 = -999;
/// Maximum allowed base-10 exponent (`10^999`).
pub const MAX_EXP: i32 = 999;

/// Exact powers of 10 from `10^0` through `10^38` (largest power fitting in `u128`).
const POW10: [u128; 39] = {
    let mut table = [1u128; 39];
    let mut i = 1;
    while i < 39 {
        table[i] = table[i - 1] * 10;
        i += 1;
    }
    table
};

/// `10^34 - 1`: largest normalized 34-digit unsigned mantissa.
const MAX_MANTISSA_34: u128 = POW10[34] - 1;

/// Exact status tag of a [`CalcDecimal`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum DecimalKind {
    #[default]
    Finite = 0,
    /// Mathematically undefined result (division by zero, `tan(90°)`, `sqrt(-1)`, `ln(0)`).
    Undefined = 1,
    /// Domain overflow or invalid operation (exponent beyond `±999`).
    Error = 2,
}

/// Angle unit used by trigonometric functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AngleUnit {
    #[default]
    Deg,
    Rad,
}

/// Localized numeric separators matching macOS Calculator conventions for Mako's 6 languages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NumberSeparators {
    pub decimal: char,
    pub thousands: char,
}

impl NumberSeparators {
    pub const fn for_language(lang: Language) -> Self {
        match lang {
            Language::EnUs => Self {
                decimal: '.',
                thousands: ',',
            },
            Language::FrFr => Self {
                decimal: ',',
                thousands: '\u{202F}',
            },
            Language::PtBr | Language::EsEs | Language::DeDe | Language::ItIt => Self {
                decimal: ',',
                thousands: '.',
            },
        }
    }
}

/// Formatting policy for rendering a [`CalcDecimal`] to text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormatOptions {
    pub lang: Language,
    pub use_thousands: bool,
    /// Maximum significant digits when in automatic mode.
    pub max_sig: usize,
    /// Optional fixed decimal places (`0..=15`) when chosen by the user.
    pub fixed_decimals: Option<u8>,
    /// Compact preview format for the History sidebar (4 significant digits).
    pub compact_history: bool,
}

impl FormatOptions {
    pub const fn basic(lang: Language, use_thousands: bool, fixed_decimals: Option<u8>) -> Self {
        Self {
            lang,
            use_thousands,
            max_sig: 9,
            fixed_decimals,
            compact_history: false,
        }
    }

    pub const fn scientific(
        lang: Language,
        use_thousands: bool,
        fixed_decimals: Option<u8>,
    ) -> Self {
        Self {
            lang,
            use_thousands,
            max_sig: 10,
            fixed_decimals,
            compact_history: false,
        }
    }

    pub const fn history(lang: Language, use_thousands: bool) -> Self {
        Self {
            lang,
            use_thousands,
            max_sig: 4,
            fixed_decimals: None,
            compact_history: true,
        }
    }
}

/// 24-byte `Copy` base-10 floating-point decimal stored entirely on the stack.
///
/// Value when `kind == DecimalKind::Finite`: `(-1)^neg * mantissa * 10^exp`.
/// Stored as `[u64; 2]` instead of `i128` so alignment stays 8 bytes (`size_of == 24`, not 32).
#[derive(Clone, Copy)]
pub struct CalcDecimal {
    mag: [u64; 2],
    exp: i16,
    neg: bool,
    kind: DecimalKind,
}

impl Default for CalcDecimal {
    fn default() -> Self {
        Self::ZERO
    }
}

impl fmt::Debug for CalcDecimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            DecimalKind::Undefined | DecimalKind::Error => {
                f.debug_tuple("CalcDecimal").field(&self.kind).finish()
            }
            DecimalKind::Finite => write!(
                f,
                "CalcDecimal({}{}e{})",
                if self.neg { "-" } else { "" },
                self.mantissa(),
                self.exp
            ),
        }
    }
}

impl PartialEq for CalcDecimal {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind
            && self.neg == other.neg
            && self.exp == other.exp
            && self.mag == other.mag
    }
}

impl Eq for CalcDecimal {}

impl CalcDecimal {
    pub const ZERO: Self = Self {
        mag: [0, 0],
        exp: 0,
        neg: false,
        kind: DecimalKind::Finite,
    };
    pub const ONE: Self = Self::from_u128_raw(1, 0, false);
    pub const TWO: Self = Self::from_u128_raw(2, 0, false);
    pub const THREE: Self = Self::from_u128_raw(3, 0, false);
    pub const TEN: Self = Self::from_u128_raw(1, 1, false);
    pub const HUNDRED: Self = Self::from_u128_raw(1, 2, false);
    pub const UNDEFINED: Self = Self {
        mag: [0, 0],
        exp: 0,
        neg: false,
        kind: DecimalKind::Undefined,
    };
    pub const ERROR: Self = Self {
        mag: [0, 0],
        exp: 0,
        neg: false,
        kind: DecimalKind::Error,
    };

    /// `π` to 34 significant digits.
    pub const PI: Self = Self::from_u128_raw(3141592653589793238462643383279503, -33, false);
    /// `e` to 34 significant digits.
    pub const E: Self = Self::from_u128_raw(2718281828459045235360287471352662, -33, false);
    /// `ln(10)` to 34 significant digits.
    const LN10: Self = Self::from_u128_raw(2302585092994045684017991454684364, -33, false);
    /// `ln(2)` to 34 significant digits.
    const LN2: Self = Self::from_u128_raw(6931471805599453094172321214581766, -34, false);

    const fn from_u128_raw(mag: u128, exp: i16, neg: bool) -> Self {
        Self {
            mag: [mag as u64, (mag >> 64) as u64],
            exp,
            neg,
            kind: DecimalKind::Finite,
        }
    }

    #[inline]
    pub const fn mantissa(self) -> u128 {
        (self.mag[0] as u128) | ((self.mag[1] as u128) << 64)
    }

    #[inline]
    pub const fn exponent(self) -> i32 {
        self.exp as i32
    }

    #[inline]
    pub const fn kind(self) -> DecimalKind {
        self.kind
    }

    #[inline]
    pub const fn is_finite(self) -> bool {
        matches!(self.kind, DecimalKind::Finite)
    }

    #[inline]
    pub const fn is_zero(self) -> bool {
        self.is_finite() && self.mantissa() == 0
    }

    #[inline]
    pub const fn is_negative(self) -> bool {
        self.is_finite() && self.neg && self.mantissa() != 0
    }

    pub fn from_i64(value: i64) -> Self {
        Self::from_parts(value.unsigned_abs() as u128, 0, value < 0)
    }

    pub fn from_u128(value: u128) -> Self {
        Self::from_parts(value, 0, false)
    }

    pub fn from_f64(value: f64) -> Self {
        if value.is_nan() || value.is_infinite() {
            return Self::UNDEFINED;
        }
        if value == 0.0 {
            return Self::ZERO;
        }
        // Round-trip through decimal scientific notation with 16 significant digits so IEEE binary
        // noise such as 0.30000000000000004 becomes clean 0.3 when appropriate.
        let s = format!("{value:.15e}");
        Self::parse_ascii(&s).unwrap_or(Self::ERROR)
    }

    /// Converts to `f64` (saturating to infinity when outside `f64` exponent range).
    pub fn to_f64(self) -> f64 {
        if !self.is_finite() {
            return f64::NAN;
        }
        if self.is_zero() {
            return 0.0;
        }
        let m = self.mantissa() as f64;
        let e = self.exponent();
        let val = if e >= 0 {
            m * 10f64.powi(e)
        } else {
            m / 10f64.powi(-e)
        };
        if self.neg { -val } else { val }
    }

    /// Normalizes `(mantissa, exp, neg)` into canonical 34-digit form with trailing zeros stripped.
    pub fn from_parts(mut mag: u128, mut exp: i32, neg: bool) -> Self {
        if mag == 0 {
            return Self::ZERO;
        }
        // Round half-to-even if more than 34 significant digits.
        while mag > MAX_MANTISSA_34 {
            let rem = mag % 10;
            mag /= 10;
            if rem > 5 || (rem == 5 && (mag & 1) == 1) {
                mag += 1;
            }
            exp += 1;
        }
        // Strip trailing decimal zeros so equal values share a single representation.
        while mag > 0 && mag.is_multiple_of(10) {
            mag /= 10;
            exp += 1;
        }
        // Check scientific exponent bounds based on the leading digit's order of magnitude.
        let sci_exp = exp + (count_digits(mag) as i32 - 1);
        if sci_exp > MAX_EXP {
            return Self::ERROR;
        }
        if sci_exp < MIN_EXP {
            return Self::ZERO;
        }
        // Guarantee `exp` fits comfortably inside `i16`.
        let exp = exp.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        Self::from_u128_raw(mag, exp, neg)
    }

    /// Parses an ASCII numeric string (decimal point `.`, optional sign and `e`/`E` exponent).
    pub fn parse_ascii(input: &str) -> Option<Self> {
        let s = input.trim();
        if s.is_empty() {
            return None;
        }
        let (neg, rest) = if let Some(r) = s.strip_prefix('-') {
            (true, r)
        } else if let Some(r) = s.strip_prefix('+') {
            (false, r)
        } else {
            (false, s)
        };
        let (mant_str, explicit_exp) = match rest.find(['e', 'E']) {
            Some(idx) => {
                let exp_part = rest[idx + 1..].parse::<i32>().ok()?;
                (&rest[..idx], exp_part)
            }
            None => (rest, 0),
        };
        if mant_str.is_empty() {
            return None;
        }
        let mut mag: u128 = 0;
        let mut sig_seen = 0usize;
        let mut extra_int_zeros = 0i32;
        let mut frac_digits = 0i32;
        let mut saw_dot = false;
        let mut saw_any_digit = false;
        let mut round_digit: u8 = 0;
        let mut sticky = false;

        for b in mant_str.bytes() {
            match b {
                b'.' if !saw_dot => saw_dot = true,
                b'0'..=b'9' => {
                    saw_any_digit = true;
                    let d = b - b'0';
                    if sig_seen == 0 && d == 0 {
                        if saw_dot {
                            frac_digits += 1;
                        }
                        continue;
                    }
                    if sig_seen < MAX_SIG_DIGITS {
                        mag = mag * 10 + u128::from(d);
                        sig_seen += 1;
                        if saw_dot {
                            frac_digits += 1;
                        }
                    } else {
                        if sig_seen == MAX_SIG_DIGITS {
                            round_digit = d;
                        } else if d != 0 {
                            sticky = true;
                        }
                        sig_seen += 1;
                        if !saw_dot {
                            extra_int_zeros += 1;
                        }
                    }
                }
                _ => return None,
            }
        }
        if !saw_any_digit {
            return None;
        }
        if mag == 0 {
            return Some(Self::ZERO);
        }
        if round_digit > 5 || (round_digit == 5 && (sticky || (mag & 1) == 1)) {
            mag += 1;
        }
        let exp = explicit_exp
            .saturating_sub(frac_digits)
            .saturating_add(extra_int_zeros);
        Some(Self::from_parts(mag, exp, neg))
    }

    /// Parses a canonical invariant decimal string saved in history JSON.
    pub fn to_exact_string(self) -> String {
        match self.kind {
            DecimalKind::Undefined => "undefined".to_string(),
            DecimalKind::Error => "error".to_string(),
            DecimalKind::Finite => {
                if self.is_zero() {
                    return "0".to_string();
                }
                let digits = self.mantissa().to_string();
                let mut out = String::with_capacity(digits.len() + 8);
                if self.neg {
                    out.push('-');
                }
                out.push_str(&digits);
                if self.exp != 0 {
                    out.push('e');
                    out.push_str(&self.exp.to_string());
                }
                out
            }
        }
    }

    #[inline]
    pub const fn negate(self) -> Self {
        if !self.is_finite() || self.mantissa() == 0 {
            self
        } else {
            Self {
                neg: !self.neg,
                ..self
            }
        }
    }

    #[inline]
    pub const fn abs(self) -> Self {
        if !self.is_finite() {
            self
        } else {
            Self { neg: false, ..self }
        }
    }

    /// Scientific exponent `floor(log10(|self|))` for non-zero finite values.
    pub fn sci_exponent(self) -> i32 {
        self.exponent() + count_digits(self.mantissa()) as i32 - 1
    }

    /// Returns `true` when this finite number has no fractional part.
    pub fn is_integer(self) -> bool {
        if !self.is_finite() {
            return false;
        }
        if self.is_zero() {
            return true;
        }
        self.exp >= 0
    }

    /// Converts to `i64` if finite, integral, and inside `i64::MIN..=i64::MAX`.
    pub fn to_i64_exact(self) -> Option<i64> {
        if !self.is_integer() {
            return None;
        }
        if self.is_zero() {
            return Some(0);
        }
        let exp = self.exp as usize;
        if exp > 18 {
            return None;
        }
        let scaled = self.mantissa().checked_mul(POW10[exp])?;
        if self.neg {
            if scaled == (i64::MAX as u128) + 1 {
                Some(i64::MIN)
            } else {
                i64::try_from(scaled).ok().map(|v| -v)
            }
        } else {
            i64::try_from(scaled).ok()
        }
    }

    /// Exact magnitude comparison for finite values.
    pub fn cmp_abs(self, other: Self) -> Ordering {
        match (self.is_zero(), other.is_zero()) {
            (true, true) => return Ordering::Equal,
            (true, false) => return Ordering::Less,
            (false, true) => return Ordering::Greater,
            (false, false) => {}
        }
        match self.sci_exponent().cmp(&other.sci_exponent()) {
            Ordering::Equal => {
                let da = count_digits(self.mantissa());
                let db = count_digits(other.mantissa());
                let max_d = da.max(db);
                let ma = self.mantissa() * POW10[max_d - da];
                let mb = other.mantissa() * POW10[max_d - db];
                ma.cmp(&mb)
            }
            ord => ord,
        }
    }

    /// Exact signed comparison for finite values.
    pub fn cmp_finite(self, other: Self) -> Ordering {
        match (self.is_negative(), other.is_negative()) {
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => self.cmp_abs(other),
            (true, true) => other.cmp_abs(self),
        }
    }

    fn add_same_sign(self, rhs: Self, neg: bool) -> Self {
        // Order so `big` has the larger exponent (or larger magnitude).
        let (big, small) = if self.exp >= rhs.exp {
            (self, rhs)
        } else {
            (rhs, self)
        };
        let exp_diff = i32::from(big.exp) - i32::from(small.exp);
        let big_d = count_digits(big.mantissa());
        let small_d = count_digits(small.mantissa());
        // If `small` lies completely below 36 digits of `big`, only check if it rounds up.
        if exp_diff > 36 + (big_d as i32 - small_d as i32) {
            return big;
        }
        let mut bm = big.mantissa();
        let mut sm = small.mantissa();
        let mut be = i32::from(big.exp);
        let mut se = i32::from(small.exp);

        // Shift `bm` left as far as fits inside 37 digits to keep maximum overlap.
        let shift_up = (37usize.saturating_sub(big_d)).min((be - se) as usize);
        bm *= POW10[shift_up];
        be -= shift_up as i32;

        // If `small` still has a smaller exponent, shift `small` right with sticky rounding.
        let mut sticky = false;
        let mut round_d = 0u8;
        while se < be && sm > 0 {
            let rem = (sm % 10) as u8;
            if se + 1 == be {
                round_d = rem;
            } else if rem != 0 {
                sticky = true;
            }
            sm /= 10;
            se += 1;
        }
        let mut sum = bm + sm;
        if round_d > 5 || (round_d == 5 && (sticky || (sum & 1) == 1)) {
            sum += 1;
        }
        Self::from_parts(sum, be, neg)
    }

    fn sub_same_sign(self, rhs: Self, result_neg_if_self_ge: bool) -> Self {
        let ord = self.cmp_abs(rhs);
        if ord == Ordering::Equal {
            return Self::ZERO;
        }
        let (big, small, neg) = if ord == Ordering::Greater {
            (self, rhs, result_neg_if_self_ge)
        } else {
            (rhs, self, !result_neg_if_self_ge)
        };
        let exp_diff = big.sci_exponent() - small.sci_exponent();
        if exp_diff > 37 {
            return Self::from_parts(big.mantissa(), big.exponent(), neg);
        }
        let mut bm = big.mantissa();
        let mut sm = small.mantissa();
        let mut be = big.exponent();
        let mut se = small.exponent();

        if be >= se {
            let big_d = count_digits(bm);
            let shift_up = (37usize.saturating_sub(big_d)).min((be - se) as usize);
            bm *= POW10[shift_up];
            be -= shift_up as i32;
            let mut rem_low = 0u128;
            let mut shift_down = 0usize;
            while se < be && sm > 0 {
                let d = sm % 10;
                if shift_down < 38 {
                    rem_low += d * POW10[shift_down];
                } else if d != 0 {
                    rem_low = rem_low.max(1);
                }
                sm /= 10;
                se += 1;
                shift_down += 1;
            }
            let mut diff = bm - sm;
            if rem_low > 0 {
                // Borrow from the integer part; compare remaining fractional borrow with half.
                let half = if shift_down > 0 && shift_down <= 38 {
                    POW10[shift_down] / 2
                } else {
                    0
                };
                if shift_down > 0 && shift_down <= 38 {
                    if rem_low > half || (rem_low == half && (diff & 1) == 1) {
                        diff -= 1;
                    }
                } else if shift_down > 38 {
                    // Borrow is tiny (< 1e-38 ULP); keep exact rounded value.
                }
            }
            Self::from_parts(diff, be, neg)
        } else {
            let small_d = count_digits(sm);
            let shift_up = (37usize.saturating_sub(small_d)).min((se - be) as usize);
            sm *= POW10[shift_up];
            se -= shift_up as i32;
            let mut rem_low = 0u128;
            let mut shift_down = 0usize;
            while be < se && bm > 0 {
                let d = bm % 10;
                if shift_down < 38 {
                    rem_low += d * POW10[shift_down];
                }
                bm /= 10;
                be += 1;
                shift_down += 1;
            }
            // Wait: because `big > small`, if `be < se`, `bm` must be shifted down by `<= 3` digits
            // only if `big` had more trailing precision; handle exact borrow cleanly.
            let mut diff = bm.saturating_sub(sm);
            let half = if shift_down > 0 && shift_down <= 38 {
                POW10[shift_down] / 2
            } else {
                0
            };
            if shift_down > 0
                && shift_down <= 38
                && rem_low >= half
                && (rem_low > half || (diff & 1) == 1)
            {
                diff += 1;
            }
            Self::from_parts(diff, be, neg)
        }
    }

    /// Truncates fractional digits toward zero.
    pub fn trunc(self) -> Self {
        if !self.is_finite() || self.is_zero() {
            return self;
        }
        if self.exp >= 0 {
            return self;
        }
        let drop = (-self.exp) as usize;
        if drop >= count_digits(self.mantissa()) {
            return Self::ZERO;
        }
        Self::from_parts(self.mantissa() / POW10[drop], 0, self.neg)
    }

    /// Rounds to the nearest integer (half away from zero).
    pub fn round_int(self) -> Self {
        if !self.is_finite() || self.is_zero() || self.exp >= 0 {
            return self;
        }
        let drop = (-self.exp) as usize;
        let digits = count_digits(self.mantissa());
        if drop > digits {
            return Self::ZERO;
        }
        let divisor = POW10[drop];
        let mut whole = self.mantissa() / divisor;
        let rem = self.mantissa() % divisor;
        if rem >= divisor / 2 {
            whole += 1;
        }
        Self::from_parts(whole, 0, self.neg)
    }

    pub fn reciprocal(self) -> Self {
        Self::ONE.div(self)
    }

    pub fn square(self) -> Self {
        self.mul(self)
    }

    pub fn cube(self) -> Self {
        self.mul(self).mul(self)
    }

    /// Exact factorial for integers `0..=449` (fits in `exp <= 999`); rejects negatives/fractions.
    pub fn factorial(self) -> Self {
        if !self.is_finite() {
            return self;
        }
        let Some(n) = self.to_i64_exact() else {
            return Self::UNDEFINED;
        };
        if !(0..=449).contains(&n) {
            return if n < 0 {
                Self::UNDEFINED
            } else {
                Self::ERROR
            };
        }
        let mut acc = Self::ONE;
        for k in 2..=n {
            acc = acc.mul(Self::from_i64(k));
        }
        acc
    }

    /// Square root refined via Newton-Raphson in `CalcDecimal` (supports `exp` up to `±999`).
    pub fn sqrt(self) -> Self {
        if !self.is_finite() {
            return self;
        }
        if self.is_negative() {
            return Self::UNDEFINED;
        }
        if self.is_zero() {
            return Self::ZERO;
        }
        // Shift exponent by an even integer so `f64` seed never overflows/underflows.
        let sci = self.sci_exponent();
        let shift = (sci / 2) * 2;
        let normalized = Self::from_parts(self.mantissa(), self.exponent() - shift, false);
        let seed_f = normalized.to_f64().sqrt();
        let mut x = Self::from_parts(
            Self::from_f64(seed_f).mantissa(),
            Self::from_f64(seed_f).exponent() + shift / 2,
            false,
        );
        for _ in 0..5 {
            if !x.is_finite() || x.is_zero() {
                return Self::ERROR;
            }
            let next = x.add(self.div(x)).div(Self::TWO);
            if next == x {
                break;
            }
            x = next;
        }
        // Snap exact integer roots (e.g. `sqrt(144) == 12`, `sqrt(81) == 9`).
        let rounded = x.round_int();
        if rounded.square() == self {
            rounded
        } else {
            x
        }
    }

    /// Cube root refined via Newton-Raphson in `CalcDecimal` (supports negative inputs).
    pub fn cbrt(self) -> Self {
        if !self.is_finite() || self.is_zero() {
            return self;
        }
        let neg = self.neg;
        let pos = self.abs();
        let sci = pos.sci_exponent();
        let shift = sci.div_euclid(3) * 3;
        let normalized = Self::from_parts(pos.mantissa(), pos.exponent() - shift, false);
        let seed_f = normalized.to_f64().cbrt();
        let seed_d = Self::from_f64(seed_f);
        let mut x = Self::from_parts(seed_d.mantissa(), seed_d.exponent() + shift / 3, false);
        for _ in 0..6 {
            if !x.is_finite() || x.is_zero() {
                return Self::ERROR;
            }
            let next = x.mul(Self::TWO).add(pos.div(x.square())).div(Self::THREE);
            if next == x {
                break;
            }
            x = next;
        }
        let rounded = x.round_int();
        let out = if rounded.cube() == pos { rounded } else { x };
        if neg { out.negate() } else { out }
    }

    /// Natural logarithm supporting `10^-999..=10^999`.
    pub fn ln(self) -> Self {
        if !self.is_finite() {
            return self;
        }
        if self.is_zero() || self.is_negative() {
            return Self::UNDEFINED;
        }
        if self == Self::ONE {
            return Self::ZERO;
        }
        let sci = self.sci_exponent();
        let normalized = Self::from_parts(self.mantissa(), self.exponent() - sci, false);
        let ln_norm = Self::from_f64(normalized.to_f64().ln());
        if sci == 0 {
            ln_norm
        } else {
            ln_norm.add(Self::from_i64(i64::from(sci)).mul(Self::LN10))
        }
    }

    pub fn log10(self) -> Self {
        if !self.is_finite() {
            return self;
        }
        if self.is_zero() || self.is_negative() {
            return Self::UNDEFINED;
        }
        // Exact integer powers of 10 (`log10(1000) == 3`).
        if self.mantissa() == 1 {
            return Self::from_i64(i64::from(self.exp));
        }
        let sci = self.sci_exponent();
        let normalized = Self::from_parts(self.mantissa(), self.exponent() - sci, false);
        Self::from_i64(i64::from(sci)).add(Self::from_f64(normalized.to_f64().log10()))
    }

    pub fn log2(self) -> Self {
        if !self.is_finite() {
            return self;
        }
        if self.is_zero() || self.is_negative() {
            return Self::UNDEFINED;
        }
        // Detect exact powers of 2 quickly for integer inputs.
        if let Some(n) = self.to_i64_exact()
            && n > 0
            && (n as u64).is_power_of_two()
        {
            return Self::from_i64(i64::from((n as u64).trailing_zeros()));
        }
        self.ln().div(Self::LN2)
    }

    pub fn log_base(self, base: Self) -> Self {
        if let Some(err) = propagate_error(self, base) {
            return err;
        }
        if self.is_zero()
            || self.is_negative()
            || base.is_zero()
            || base.is_negative()
            || base == Self::ONE
        {
            return Self::UNDEFINED;
        }
        let approx = self.ln().div(base.ln());
        if approx.is_finite() {
            let f = approx.to_f64();
            let rounded = f.round();
            if (f - rounded).abs() < 1e-12 && rounded.abs() <= 1000.0 {
                let k = rounded as i64;
                if base.pow(Self::from_i64(k)) == self {
                    return Self::from_i64(k);
                }
            }
        }
        approx
    }

    /// Exponential `e^self` split across `ln(10)` so values up to `10^999` never overflow `f64`.
    pub fn exp(self) -> Self {
        if !self.is_finite() {
            return self;
        }
        if self.is_zero() {
            return Self::ONE;
        }
        let k_est = self.div(Self::LN10).round_int();
        let Some(k) = k_est.to_i64_exact() else {
            return if self.neg { Self::ZERO } else { Self::ERROR };
        };
        if k > MAX_EXP as i64 + 1 {
            return Self::ERROR;
        }
        if k < MIN_EXP as i64 - 1 {
            return Self::ZERO;
        }
        let rem = self.sub(k_est.mul(Self::LN10)).to_f64();
        let base = Self::from_f64(rem.exp());
        Self::from_parts(base.mantissa(), base.exponent() + k as i32, false)
    }

    pub fn pow10(self) -> Self {
        if !self.is_finite() {
            return self;
        }
        if let Some(n) = self.to_i64_exact() {
            if n > MAX_EXP as i64 {
                return Self::ERROR;
            }
            if n < MIN_EXP as i64 {
                return Self::ZERO;
            }
            return Self::from_parts(1, n as i32, false);
        }
        Self::TEN.pow(self)
    }

    pub fn pow2(self) -> Self {
        Self::TWO.pow(self)
    }

    /// Exact binary exponentiation for integer exponents; falls back to `exp(y * ln(x))`.
    pub fn pow(self, exponent: Self) -> Self {
        if let Some(err) = propagate_error(self, exponent) {
            return err;
        }
        if exponent.is_zero() {
            return Self::ONE;
        }
        if self.is_zero() {
            return if exponent.is_negative() {
                Self::UNDEFINED
            } else {
                Self::ZERO
            };
        }
        if self == Self::ONE {
            return Self::ONE;
        }
        if let Some(n) = exponent.to_i64_exact() {
            return self.pow_i64(n);
        }
        if self.is_negative() {
            return Self::UNDEFINED;
        }
        exponent.mul(self.ln()).exp()
    }

    fn pow_i64(self, n: i64) -> Self {
        if n == 0 {
            return Self::ONE;
        }
        let neg_exp = n < 0;
        let mut p = n.unsigned_abs();
        let mut base = self;
        let mut acc = Self::ONE;
        while p > 0 {
            if (p & 1) == 1 {
                acc = acc.mul(base);
                if !acc.is_finite() {
                    return if neg_exp { Self::ZERO } else { acc };
                }
            }
            p >>= 1;
            if p > 0 {
                base = base.mul(base);
                if !base.is_finite() {
                    return if neg_exp { Self::ZERO } else { base };
                }
            }
        }
        if neg_exp { acc.reciprocal() } else { acc }
    }

    /// `y`-th root of `self` (`ʸ√x`), handling integer odd roots of negative bases cleanly.
    pub fn root(self, degree: Self) -> Self {
        if let Some(err) = propagate_error(self, degree) {
            return err;
        }
        if degree.is_zero() {
            return Self::UNDEFINED;
        }
        if degree == Self::TWO {
            return self.sqrt();
        }
        if degree == Self::THREE {
            return self.cbrt();
        }
        if self.is_negative() {
            if let Some(n) = degree.to_i64_exact()
                && n % 2 != 0
            {
                return self.abs().pow(degree.reciprocal()).negate();
            }
            return Self::UNDEFINED;
        }
        self.pow(degree.reciprocal())
    }

    fn reduce_deg(self) -> f64 {
        let cycle = Self::from_i64(360);
        let q = self.div(cycle).trunc();
        let mut rem = self.sub(q.mul(cycle)).to_f64();
        if rem < 0.0 {
            rem += 360.0;
        }
        rem
    }

    pub fn sin(self, unit: AngleUnit) -> Self {
        if !self.is_finite() {
            return self;
        }
        match unit {
            AngleUnit::Deg => {
                let deg = self.reduce_deg();
                match exact_angle_key(deg) {
                    Some(0 | 180) => Self::ZERO,
                    Some(30 | 150) => Self::from_parts(5, -1, false),
                    Some(90) => Self::ONE,
                    Some(210 | 330) => Self::from_parts(5, -1, true),
                    Some(270) => Self::ONE.negate(),
                    _ => Self::from_f64(deg.to_radians().sin()),
                }
            }
            AngleUnit::Rad => Self::from_f64(self.to_f64().sin()),
        }
    }

    pub fn cos(self, unit: AngleUnit) -> Self {
        if !self.is_finite() {
            return self;
        }
        match unit {
            AngleUnit::Deg => {
                let deg = self.reduce_deg();
                match exact_angle_key(deg) {
                    Some(0) => Self::ONE,
                    Some(60 | 300) => Self::from_parts(5, -1, false),
                    Some(90 | 270) => Self::ZERO,
                    Some(120 | 240) => Self::from_parts(5, -1, true),
                    Some(180) => Self::ONE.negate(),
                    _ => Self::from_f64(deg.to_radians().cos()),
                }
            }
            AngleUnit::Rad => Self::from_f64(self.to_f64().cos()),
        }
    }

    pub fn tan(self, unit: AngleUnit) -> Self {
        if !self.is_finite() {
            return self;
        }
        match unit {
            AngleUnit::Deg => {
                let deg = self.reduce_deg();
                match exact_angle_key(deg) {
                    Some(0 | 180) => Self::ZERO,
                    Some(45 | 225) => Self::ONE,
                    Some(135 | 315) => Self::ONE.negate(),
                    Some(90 | 270) => Self::UNDEFINED,
                    _ => Self::from_f64(deg.to_radians().tan()),
                }
            }
            AngleUnit::Rad => Self::from_f64(self.to_f64().tan()),
        }
    }

    pub fn asin(self, unit: AngleUnit) -> Self {
        if !self.is_finite() {
            return self;
        }
        let v = self.to_f64();
        if !(-1.0..=1.0).contains(&v) {
            return Self::UNDEFINED;
        }
        let rad = v.asin();
        Self::from_f64(match unit {
            AngleUnit::Deg => rad.to_degrees(),
            AngleUnit::Rad => rad,
        })
    }

    pub fn acos(self, unit: AngleUnit) -> Self {
        if !self.is_finite() {
            return self;
        }
        let v = self.to_f64();
        if !(-1.0..=1.0).contains(&v) {
            return Self::UNDEFINED;
        }
        let rad = v.acos();
        Self::from_f64(match unit {
            AngleUnit::Deg => rad.to_degrees(),
            AngleUnit::Rad => rad,
        })
    }

    pub fn atan(self, unit: AngleUnit) -> Self {
        if !self.is_finite() {
            return self;
        }
        let rad = self.to_f64().atan();
        Self::from_f64(match unit {
            AngleUnit::Deg => rad.to_degrees(),
            AngleUnit::Rad => rad,
        })
    }

    pub fn sinh(self) -> Self {
        if !self.is_finite() {
            return self;
        }
        Self::from_f64(self.to_f64().sinh())
    }

    pub fn cosh(self) -> Self {
        if !self.is_finite() {
            return self;
        }
        Self::from_f64(self.to_f64().cosh())
    }

    pub fn tanh(self) -> Self {
        if !self.is_finite() {
            return self;
        }
        Self::from_f64(self.to_f64().tanh())
    }

    pub fn asinh(self) -> Self {
        if !self.is_finite() {
            return self;
        }
        Self::from_f64(self.to_f64().asinh())
    }

    pub fn acosh(self) -> Self {
        if !self.is_finite() {
            return self;
        }
        let v = self.to_f64();
        if v < 1.0 {
            return Self::UNDEFINED;
        }
        Self::from_f64(v.acosh())
    }

    pub fn atanh(self) -> Self {
        if !self.is_finite() {
            return self;
        }
        let v = self.to_f64();
        if !(-1.0 < v && v < 1.0) {
            return Self::UNDEFINED;
        }
        Self::from_f64(v.atanh())
    }

    /// Formats this finite decimal according to `opts`, returning `None` for non-finite values
    /// so callers pull localized error words from `CalculatorStrings`.
    pub fn format(self, opts: FormatOptions) -> Option<String> {
        if !self.is_finite() {
            return None;
        }
        let sep = NumberSeparators::for_language(opts.lang);
        if self.is_zero() {
            return Some(if let Some(dec) = opts.fixed_decimals {
                if dec > 0 {
                    format!("0{}{}", sep.decimal, "0".repeat(dec as usize))
                } else {
                    "0".to_string()
                }
            } else {
                "0".to_string()
            });
        }

        let max_sig = opts.max_sig.clamp(1, MAX_SIG_DIGITS);
        let sci = self.sci_exponent();

        if let Some(fixed) = opts.fixed_decimals {
            let fixed = fixed.min(15) as usize;
            let use_sci = sci >= max_sig as i32 || sci < -(fixed as i32) - 1;
            if !use_sci {
                return Some(format_fixed(self, fixed, sep, opts.use_thousands));
            }
        }

        let use_sci = if opts.compact_history {
            sci >= 6 || sci <= -4
        } else {
            sci >= max_sig as i32 || sci <= -(max_sig as i32) + 1
        };

        if use_sci {
            return Some(format_scientific(self, max_sig, sep));
        }

        // Standard decimal rounded to `max_sig` significant digits.
        let (digits, rounded_exp) = round_mantissa_to_sig(self.mantissa(), self.exponent(), max_sig);
        Some(format_decimal_digits(
            &digits,
            rounded_exp,
            self.neg,
            sep,
            opts.use_thousands,
            false,
        ))
    }
}

impl core::ops::Add for CalcDecimal {
    type Output = Self;

    fn add(self, rhs: Self) -> Self {
        if let Some(err) = propagate_error(self, rhs) {
            return err;
        }
        if self.is_zero() {
            return rhs;
        }
        if rhs.is_zero() {
            return self;
        }
        if self.neg != rhs.neg {
            return if self.neg {
                rhs.sub_same_sign(self.abs(), false)
            } else {
                self.sub_same_sign(rhs.abs(), false)
            };
        }
        self.add_same_sign(rhs, self.neg)
    }
}

impl core::ops::Sub for CalcDecimal {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self {
        self.add(rhs.negate())
    }
}

impl core::ops::Mul for CalcDecimal {
    type Output = Self;

    fn mul(self, rhs: Self) -> Self {
        if let Some(err) = propagate_error(self, rhs) {
            return err;
        }
        if self.is_zero() || rhs.is_zero() {
            return Self::ZERO;
        }
        let neg = self.neg != rhs.neg;
        let a = self.mantissa();
        let b = rhs.mantissa();
        let mut exp = self.exponent() + rhs.exponent();

        if let Some(prod) = a.checked_mul(b) {
            return Self::from_parts(prod, exp, neg);
        }
        let (mut lo, mut hi) = mul_u128_wide(a, b);
        let mut rem: u64 = 0;
        let mut sticky = false;
        while hi > 0 || lo > MAX_MANTISSA_34 {
            let (new_lo, new_hi, d) = div_u256_by_10(lo, hi);
            if rem != 0 {
                sticky = true;
            }
            rem = d;
            lo = new_lo;
            hi = new_hi;
            exp += 1;
        }
        if rem > 5 || (rem == 5 && (sticky || (lo & 1) == 1)) {
            lo += 1;
        }
        Self::from_parts(lo, exp, neg)
    }
}

impl core::ops::Div for CalcDecimal {
    type Output = Self;

    fn div(self, rhs: Self) -> Self {
        if let Some(err) = propagate_error(self, rhs) {
            return err;
        }
        if rhs.is_zero() {
            return Self::UNDEFINED;
        }
        if self.is_zero() {
            return Self::ZERO;
        }
        let neg = self.neg != rhs.neg;
        let a = self.mantissa();
        let b = rhs.mantissa();
        let mut exp = self.exponent() - rhs.exponent();

        let mut q = a / b;
        let mut rem = a % b;
        while q == 0 && rem != 0 {
            rem *= 10;
            q = rem / b;
            rem %= b;
            exp -= 1;
        }
        while rem != 0 && q < POW10[33] {
            rem *= 10;
            let digit = rem / b;
            rem %= b;
            q = q * 10 + digit;
            exp -= 1;
        }
        if rem != 0 {
            let twice = rem * 2;
            if twice > b || (twice == b && (q & 1) == 1) {
                q += 1;
            }
        }
        Self::from_parts(q, exp, neg)
    }
}

impl core::ops::Rem for CalcDecimal {
    type Output = Self;

    fn rem(self, rhs: Self) -> Self {
        if let Some(err) = propagate_error(self, rhs) {
            return err;
        }
        if rhs.is_zero() {
            return Self::UNDEFINED;
        }
        let quot = (self / rhs).trunc();
        self - quot * rhs
    }
}

impl core::ops::Neg for CalcDecimal {
    type Output = Self;

    fn neg(self) -> Self {
        self.negate()
    }
}

#[inline]
fn propagate_error(a: CalcDecimal, b: CalcDecimal) -> Option<CalcDecimal> {
    if a.kind == DecimalKind::Undefined || b.kind == DecimalKind::Undefined {
        Some(CalcDecimal::UNDEFINED)
    } else if a.kind == DecimalKind::Error || b.kind == DecimalKind::Error {
        Some(CalcDecimal::ERROR)
    } else {
        None
    }
}

#[inline]
fn count_digits(mut v: u128) -> usize {
    if v == 0 {
        return 1;
    }
    let mut n = 0;
    while v > 0 {
        v /= 10;
        n += 1;
    }
    n
}

fn exact_angle_key(deg: f64) -> Option<i32> {
    let rounded = deg.round();
    if (deg - rounded).abs() < 1e-12 {
        Some(rounded as i32 % 360)
    } else {
        None
    }
}

/// Exact 128×128 -> 256-bit unsigned multiplication returning `(lo, hi)`.
fn mul_u128_wide(a: u128, b: u128) -> (u128, u128) {
    let mask = u64::MAX as u128;
    let a0 = a & mask;
    let a1 = a >> 64;
    let b0 = b & mask;
    let b1 = b >> 64;

    let p00 = a0 * b0;
    let p01 = a0 * b1;
    let p10 = a1 * b0;
    let p11 = a1 * b1;

    let mid1 = (p00 >> 64) + (p01 & mask) + (p10 & mask);
    let lo = (p00 & mask) | (mid1 << 64);
    let hi = p11 + (p01 >> 64) + (p10 >> 64) + (mid1 >> 64);
    (lo, hi)
}

/// Divides a 256-bit unsigned integer `(lo, hi)` by 10, returning `(new_lo, new_hi, remainder)`.
fn div_u256_by_10(lo: u128, hi: u128) -> (u128, u128, u64) {
    let mut rem: u128 = 0;
    let mut out_hi: u128 = 0;
    let mut out_lo: u128 = 0;
    for chunk_idx in 0..4 {
        let shift = (3 - chunk_idx) * 64;
        let word = if shift >= 128 {
            hi >> (shift - 128)
        } else {
            lo >> shift
        } & (u64::MAX as u128);
        let cur = (rem << 64) | word;
        let q = cur / 10;
        rem = cur % 10;
        if shift >= 128 {
            out_hi |= q << (shift - 128);
        } else {
            out_lo |= q << shift;
        }
    }
    (out_lo, out_hi, rem as u64)
}

fn round_mantissa_to_sig(mut mag: u128, mut exp: i32, sig: usize) -> (String, i32) {
    let digits = count_digits(mag);
    if digits > sig {
        let drop = digits - sig;
        let div = POW10[drop];
        let rem = mag % div;
        mag /= div;
        let half = div / 2;
        if rem > half || (rem == half && (mag & 1) == 1) {
            mag += 1;
        }
        exp += drop as i32;
    }
    while mag > 0 && mag.is_multiple_of(10) {
        mag /= 10;
        exp += 1;
    }
    (mag.to_string(), exp)
}

fn format_scientific(val: CalcDecimal, max_sig: usize, sep: NumberSeparators) -> String {
    let (digits, rounded_exp) = round_mantissa_to_sig(val.mantissa(), val.exponent(), max_sig);
    let sci_exp = rounded_exp + digits.len() as i32 - 1;
    let mut out = String::with_capacity(digits.len() + 10);
    if val.neg {
        out.push('−');
    }
    let bytes = digits.as_bytes();
    out.push(bytes[0] as char);
    if bytes.len() > 1 {
        out.push(sep.decimal);
        for &b in &bytes[1..] {
            out.push(b as char);
        }
    }
    out.push('e');
    out.push_str(&sci_exp.to_string());
    out
}

fn format_fixed(val: CalcDecimal, decimals: usize, sep: NumberSeparators, group: bool) -> String {
    let target_exp = -(decimals as i32);
    let mut mag = val.mantissa();
    let mut exp = val.exponent();
    if exp < target_exp {
        let drop = (target_exp - exp) as usize;
        if drop >= count_digits(mag) {
            mag = if drop == count_digits(mag) && mag >= 5 * POW10[drop - 1] {
                1
            } else {
                0
            };
        } else {
            let div = POW10[drop];
            let rem = mag % div;
            mag /= div;
            let half = div / 2;
            if rem > half || (rem == half && (mag & 1) == 1) {
                mag += 1;
            }
        }
        exp = target_exp;
    }
    let digits = mag.to_string();
    let neg = val.neg && mag != 0;
    let mut out = format_decimal_digits(&digits, exp, neg, sep, group, true);
    if decimals > 0 {
        let cur_frac = if exp < 0 { (-exp) as usize } else { 0 };
        if cur_frac == 0 {
            out.push(sep.decimal);
            out.extend(core::iter::repeat_n('0', decimals));
        } else if cur_frac < decimals {
            out.extend(core::iter::repeat_n('0', decimals - cur_frac));
        }
    }
    out
}

/// Inserts locale thousands separators into a plain ASCII digit string (public for raw literal input).
pub fn group_integer_digits(int_digits: &str, thousands: char) -> String {
    let len = int_digits.len();
    if len <= 3 {
        return int_digits.to_string();
    }
    let mut out = String::with_capacity(len + len / 3);
    for (i, ch) in int_digits.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(thousands);
        }
        out.push(ch);
    }
    out
}

fn format_decimal_digits(
    digits: &str,
    exp: i32,
    neg: bool,
    sep: NumberSeparators,
    group: bool,
    keep_trailing_zeros: bool,
) -> String {
    let mut raw_int = String::new();
    let mut raw_frac = String::new();
    if exp >= 0 {
        raw_int.push_str(digits);
        raw_int.extend(core::iter::repeat_n('0', exp as usize));
    } else {
        let frac_len = (-exp) as usize;
        if digits.len() > frac_len {
            let split = digits.len() - frac_len;
            raw_int.push_str(&digits[..split]);
            raw_frac.push_str(&digits[split..]);
        } else {
            raw_int.push('0');
            raw_frac.extend(core::iter::repeat_n('0', frac_len - digits.len()));
            raw_frac.push_str(digits);
        }
    }
    if !keep_trailing_zeros {
        while raw_frac.ends_with('0') {
            raw_frac.pop();
        }
    }
    let mut out = String::with_capacity(raw_int.len() + raw_frac.len() + 8);
    if neg {
        out.push('−');
    }
    if group {
        out.push_str(&group_integer_digits(&raw_int, sep.thousands));
    } else {
        out.push_str(&raw_int);
    }
    if !raw_frac.is_empty() {
        out.push(sep.decimal);
        out.push_str(&raw_frac);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calc_decimal_is_24_bytes_and_copy() {
        fn assert_copy<T: Copy>() {}
        assert_copy::<CalcDecimal>();
        assert_eq!(core::mem::size_of::<CalcDecimal>(), 24);
    }

    #[test]
    fn preserves_30_digit_integer_and_exact_decimal_addition() {
        let big = CalcDecimal::parse_ascii("123456789012345678901234567890").unwrap();
        assert_eq!(big.to_exact_string(), "12345678901234567890123456789e1");
        assert_eq!(
            big.format(FormatOptions {
                lang: Language::PtBr,
                use_thousands: true,
                max_sig: 34,
                fixed_decimals: None,
                compact_history: false,
            })
            .unwrap(),
            "123.456.789.012.345.678.901.234.567.890"
        );

        let a = CalcDecimal::parse_ascii("2590").unwrap();
        let b = CalcDecimal::parse_ascii("149.90").unwrap();
        let sum = a.add(b);
        assert_eq!(
            sum.format(FormatOptions::basic(Language::PtBr, true, None))
                .unwrap(),
            "2.739,9"
        );
        let prod = sum.mul(CalcDecimal::from_i64(3));
        assert_eq!(
            prod.format(FormatOptions::basic(Language::PtBr, true, None))
                .unwrap(),
            "8.219,7"
        );
        assert_eq!(
            CalcDecimal::parse_ascii("0.1")
                .unwrap()
                .add(CalcDecimal::parse_ascii("0.2").unwrap()),
            CalcDecimal::parse_ascii("0.3").unwrap()
        );
    }

    #[test]
    fn matches_video_and_screenshot_formatting_for_scientific_and_history() {
        let lhs = CalcDecimal::parse_ascii("8888888888").unwrap();
        let rhs = CalcDecimal::parse_ascii("77777777777777").unwrap();
        let mul = lhs.mul(rhs);
        assert_eq!(
            mul.format(FormatOptions::basic(Language::PtBr, true, None))
                .unwrap(),
            "6,91358025e23"
        );
        assert_eq!(
            mul.format(FormatOptions::history(Language::PtBr, true))
                .unwrap(),
            "6,914e23"
        );

        let div = CalcDecimal::from_i64(22).div(CalcDecimal::from_i64(7));
        assert_eq!(
            div.format(FormatOptions::basic(Language::PtBr, true, None))
                .unwrap(),
            "3,14285714"
        );
        assert_eq!(
            div.format(FormatOptions::history(Language::PtBr, true))
                .unwrap(),
            "3,143"
        );
        assert_eq!(
            div.format(FormatOptions::basic(Language::EnUs, true, None))
                .unwrap(),
            "3.14285714"
        );
        assert_eq!(
            CalcDecimal::from_i64(1024)
                .format(FormatOptions::scientific(Language::FrFr, true, None))
                .unwrap(),
            "1\u{202F}024"
        );
    }

    #[test]
    fn exact_scientific_operations_and_degree_reduction() {
        assert_eq!(CalcDecimal::from_i64(144).sqrt(), CalcDecimal::from_i64(12));
        assert_eq!(CalcDecimal::from_i64(81).sqrt(), CalcDecimal::from_i64(9));
        assert_eq!(CalcDecimal::from_i64(27).cbrt(), CalcDecimal::from_i64(3));
        assert_eq!(CalcDecimal::from_i64(-8).cbrt(), CalcDecimal::from_i64(-2));
        assert_eq!(
            CalcDecimal::TWO.pow(CalcDecimal::from_i64(10)),
            CalcDecimal::from_i64(1024)
        );
        assert_eq!(CalcDecimal::from_i64(5).factorial(), CalcDecimal::from_i64(120));
        assert_eq!(CalcDecimal::from_i64(30).sin(AngleUnit::Deg), CalcDecimal::parse_ascii("0.5").unwrap());
        assert_eq!(CalcDecimal::from_i64(180).sin(AngleUnit::Deg), CalcDecimal::ZERO);
        assert_eq!(CalcDecimal::from_i64(90).cos(AngleUnit::Deg), CalcDecimal::ZERO);
        assert_eq!(CalcDecimal::from_i64(45).tan(AngleUnit::Deg), CalcDecimal::ONE);
        assert_eq!(CalcDecimal::from_i64(90).tan(AngleUnit::Deg).kind(), DecimalKind::Undefined);
        assert_eq!(CalcDecimal::from_i64(1000).log10(), CalcDecimal::THREE);
        assert_eq!(CalcDecimal::from_i64(1).div(CalcDecimal::ZERO).kind(), DecimalKind::Undefined);

        let area = CalcDecimal::PI.mul(CalcDecimal::from_i64(5).square());
        assert_eq!(
            area.format(FormatOptions::scientific(Language::PtBr, true, None))
                .unwrap(),
            "78,53981634"
        );
    }
}
