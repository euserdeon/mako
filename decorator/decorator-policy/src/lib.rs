#![forbid(unsafe_code)]
//! Pure platform-agnostic safety policy, configuration, and quarantine ledger for the optional
//! Mako Win32 third-party titlebar decorator.
//!
//! Zero OS dependencies and `#![forbid(unsafe_code)]` so every filtering rule can be verified
//! exhaustively in unit tests.

pub mod config;
pub mod policy;

pub use config::{DecoratorConfig, DecoratorConfigError, FilterMode};
pub use policy::{
    EligibilityDecision, QuarantineEntry, QuarantineLedger, RejectReason, WindowCandidate,
    evaluate_pre_module_scan, evaluate_window, normalize_exe_name,
};
