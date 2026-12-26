#![forbid(unsafe_code)]
//! Pure platform-agnostic domain logic for Mako Calculator (`mako-calculator.exe`).
//!
//! Zero OS, zero windowing, zero networking, and zero GPU dependencies.

pub mod convert;
pub mod decimal;
pub mod engine;
pub mod expr;
pub mod history;
pub mod prefs;
pub mod programmer;

pub use convert::{ConvertField, ConvertState, RATES_STALE_SECS};
pub use decimal::{
    AngleUnit, CalcDecimal, DecimalKind, FormatOptions, MAX_EXP, MAX_SIG_DIGITS, MIN_EXP,
    NumberSeparators, group_integer_digits,
};
pub use engine::{CalculatorEngine, DisplayState, MAX_UNDO_STEPS, RPN_STACK_DEPTH};
pub use expr::{
    BinaryOp, ConstKind, DisplaySpan, EvalOutcome, ExprBuf, FnLabels, MAX_TOKENS, PostfixOp, Token,
    UnaryFn,
};
pub use history::{
    HISTORY_FILE, HistoryBucket, HistoryEntry, HistoryStore, MAX_HISTORY_ENTRIES, bucket_for,
};
pub use prefs::{
    CalcMode, CalculatorPreferences, CharView, PREFS_FILE, ProgBase, WordSize, load_prefs,
    save_prefs,
};
pub use programmer::{
    CharPreview, MAX_PROG_STACK, ProgOp, ProgrammerState, decode_char_view, sign_extend,
};
