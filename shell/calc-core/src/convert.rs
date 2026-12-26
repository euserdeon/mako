//! Pure bidirectional unit/currency Converter overlay state for Mako Calculator.
//!
//! Shares all 15 categories and 53 currency tables from `shell_core::converter` (zero
//! table duplication, zero network calls). Supports live expressions in either field
//! (e.g. `150+49,90` USD → live BRL), unit swapping (`⇅`), and injected offline-first
//! currency rate overrides.

use shell_core::converter::{CurrencyRateLookup, UnitCategory, convert_by_index};

use crate::decimal::{AngleUnit, CalcDecimal};
use crate::expr::{ExprBuf, Token};

/// Which display field currently accepts keypad/keyboard input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConvertField {
    #[default]
    From,
    To,
}

/// TTL before cached currency rates are considered stale (`6 hours`).
pub const RATES_STALE_SECS: i64 = 6 * 3600;

/// Stateful bidirectional converter overlay coupled onto Basic or Scientific mode.
#[derive(Debug, Clone)]
pub struct ConvertState {
    pub enabled: bool,
    pub category: UnitCategory,
    pub from_unit: usize,
    pub to_unit: usize,
    pub active_field: ConvertField,
    pub from_expr: ExprBuf,
    pub to_expr: ExprBuf,
    /// Optional live/cached overrides storing `(ISO_CODE, usd_per_1_unit)`.
    pub rates_usd_per_unit: Vec<(String, f64)>,
    pub rates_updated_unix_s: Option<i64>,
    pub rates_date: Option<String>,
}

impl Default for ConvertState {
    fn default() -> Self {
        Self::new()
    }
}

impl ConvertState {
    pub fn new() -> Self {
        let cat = UnitCategory::Currency;
        let (from_unit, to_unit) = cat.default_pair();
        Self {
            enabled: false,
            category: cat,
            from_unit,
            to_unit,
            active_field: ConvertField::From,
            from_expr: ExprBuf::with_capacity(),
            to_expr: ExprBuf::with_capacity(),
            rates_usd_per_unit: Vec::new(),
            rates_updated_unix_s: None,
            rates_date: None,
        }
    }

    pub fn set_category(&mut self, cat: UnitCategory) {
        if self.category == cat {
            return;
        }
        self.category = cat;
        let (from_u, to_u) = cat.default_pair();
        self.from_unit = from_u;
        self.to_unit = to_u;
        self.active_field = ConvertField::From;
    }

    pub fn set_from_unit(&mut self, idx: usize) {
        if idx < self.category.units().len() {
            self.from_unit = idx;
        }
    }

    pub fn set_to_unit(&mut self, idx: usize) {
        if idx < self.category.units().len() {
            self.to_unit = idx;
        }
    }

    /// Swaps `from_unit ↔ to_unit` and keeps the active field's value intuitive.
    pub fn swap_units(&mut self) {
        std::mem::swap(&mut self.from_unit, &mut self.to_unit);
    }

    /// Selects which field receives keypad/keyboard edits (`From` or `To`).
    pub fn set_active_field(&mut self, field: ConvertField, angle: AngleUnit) {
        if self.active_field == field {
            return;
        }
        // Seed the newly focused field from the current converted value so the user can edit it immediately.
        let (from_v, to_v) = self.compute_pair(angle);
        self.active_field = field;
        match field {
            ConvertField::From => {
                if let Some(v) = from_v
                    && v.is_finite()
                {
                    self.from_expr.set_from_decimal(v);
                }
            }
            ConvertField::To => {
                if let Some(v) = to_v
                    && v.is_finite()
                {
                    self.to_expr.set_from_decimal(v);
                }
            }
        }
    }

    pub fn active_expr(&self) -> &ExprBuf {
        match self.active_field {
            ConvertField::From => &self.from_expr,
            ConvertField::To => &self.to_expr,
        }
    }

    pub fn active_expr_mut(&mut self) -> &mut ExprBuf {
        match self.active_field {
            ConvertField::From => &mut self.from_expr,
            ConvertField::To => &mut self.to_expr,
        }
    }

    /// Copies the main calculator expression/value into the active Convert field on open.
    pub fn seed_from_tokens(&mut self, tokens: &[Token], fallback_value: CalcDecimal) {
        let target = self.active_expr_mut();
        if !tokens.is_empty() {
            target.replace_from_slice(tokens);
        } else if fallback_value.is_finite() && !fallback_value.is_zero() {
            target.set_from_decimal(fallback_value);
        } else {
            target.clear();
        }
    }

    /// Installs validated currency rate overrides (`usd_per_unit > 0` and finite).
    pub fn set_rates(
        &mut self,
        rates: Vec<(String, f64)>,
        date: Option<String>,
        updated_unix_s: i64,
    ) {
        self.rates_usd_per_unit = rates
            .into_iter()
            .filter(|(c, r)| !c.is_empty() && r.is_finite() && *r > 0.0)
            .collect();
        self.rates_date = date;
        self.rates_updated_unix_s = Some(updated_unix_s);
    }

    /// True if currency rates are offline (never fetched) or older than `RATES_STALE_SECS`.
    pub fn rates_are_stale(&self, now_unix_s: i64) -> bool {
        match self.rates_updated_unix_s {
            None => true,
            Some(ts) => now_unix_s.saturating_sub(ts) >= RATES_STALE_SECS,
        }
    }

    /// Evaluates the active field's live expression and converts it bidirectionally.
    pub fn compute_pair(&self, angle: AngleUnit) -> (Option<CalcDecimal>, Option<CalcDecimal>) {
        let lookup = |code: &str| {
            self.rates_usd_per_unit
                .iter()
                .find(|(c, _)| c == code)
                .map(|(_, r)| *r)
        };
        let override_ref: Option<CurrencyRateLookup<'_>> =
            if self.rates_usd_per_unit.is_empty() {
                None
            } else {
                Some(&lookup)
            };

        match self.active_field {
            ConvertField::From => {
                let src = if self.from_expr.is_empty() {
                    CalcDecimal::ZERO
                } else {
                    self.from_expr.evaluate(angle).value
                };
                let dst = if src.is_finite() {
                    convert_by_index(
                        self.category,
                        self.from_unit,
                        self.to_unit,
                        src.to_f64(),
                        override_ref,
                    )
                    .map(CalcDecimal::from_f64)
                } else {
                    None
                };
                (Some(src), dst)
            }
            ConvertField::To => {
                let dst = if self.to_expr.is_empty() {
                    CalcDecimal::ZERO
                } else {
                    self.to_expr.evaluate(angle).value
                };
                let src = if dst.is_finite() {
                    convert_by_index(
                        self.category,
                        self.to_unit,
                        self.from_unit,
                        dst.to_f64(),
                        override_ref,
                    )
                    .map(CalcDecimal::from_f64)
                } else {
                    None
                };
                (src, Some(dst))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expr::BinaryOp;

    #[test]
    fn evaluates_live_expression_inside_convert_and_switches_direction() {
        let mut c = ConvertState::new();
        c.set_category(UnitCategory::Currency);
        // 150 + 49.90 = 199.90 USD -> BRL at fallback 5.75 = 1149.425
        for ch in [1u8, 5, 0] {
            let _ = c.from_expr.push(Token::Digit(ch));
        }
        let _ = c.from_expr.push(Token::Bin(BinaryOp::Add));
        let _ = c.from_expr.push(Token::Digit(4));
        let _ = c.from_expr.push(Token::Digit(9));
        let _ = c.from_expr.push(Token::Dot);
        let _ = c.from_expr.push(Token::Digit(9));
        let _ = c.from_expr.push(Token::Digit(0));

        let (from_v, to_v) = c.compute_pair(AngleUnit::Deg);
        let fv = from_v.unwrap().to_f64();
        let tv = to_v.unwrap().to_f64();
        assert!((fv - 199.9).abs() < 1e-9);
        assert!((tv - 199.9 * 5.75).abs() < 1e-6);

        // Live currency rate override replaces fallback immediately.
        c.set_rates(
            vec![("USD".into(), 1.0), ("BRL".into(), 1.0 / 6.0)],
            Some("2026-12-26".into()),
            1_000,
        );
        let (_, to_override) = c.compute_pair(AngleUnit::Deg);
        assert!((to_override.unwrap().to_f64() - 199.9 * 6.0).abs() < 1e-6);
        assert!(!c.rates_are_stale(1_000 + 3600));
        assert!(c.rates_are_stale(1_000 + RATES_STALE_SECS));

        // Clicking bottom field seeds it with converted value and reverses conversion.
        c.set_active_field(ConvertField::To, AngleUnit::Deg);
        c.to_expr.set_from_decimal(CalcDecimal::from_i64(600));
        let (back_usd, _) = c.compute_pair(AngleUnit::Deg);
        assert!((back_usd.unwrap().to_f64() - 100.0).abs() < 1e-6);
    }

    #[test]
    fn handles_fuel_inverse_zero_guard_and_unit_swap() {
        let mut c = ConvertState::new();
        c.set_category(UnitCategory::Fuel);
        c.from_expr.set_from_decimal(CalcDecimal::from_i64(20));
        let (_, l100) = c.compute_pair(AngleUnit::Deg);
        assert!((l100.unwrap().to_f64() - 5.0).abs() < 1e-6);

        c.swap_units();
        c.from_expr.set_from_decimal(CalcDecimal::ZERO);
        let (_, res) = c.compute_pair(AngleUnit::Deg);
        assert!(res.is_none());
    }
}
