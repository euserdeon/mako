#![forbid(unsafe_code)]
//! Pure platform-agnostic domain logic for Mako Calculator (`mako-calculator.exe`).
//!
//! Zero OS, zero windowing, zero networking, and zero GPU dependencies.

pub mod decimal;

pub use decimal::{
    AngleUnit, CalcDecimal, DecimalKind, FormatOptions, MAX_EXP, MAX_SIG_DIGITS, MIN_EXP,
    NumberSeparators, group_integer_digits,
};
