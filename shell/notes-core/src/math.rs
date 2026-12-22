//! Inline Math Notes evaluator reusing `shell_core`'s calculator and unit/currency converter.
//!
//! Supports local variables declared top-down inside a note (e.g. `rent = 2500`, `rent * 12 =`),
//! safe arithmetic, percentage phrasing, and offline unit/currency conversions in EN-US and PT-BR.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use shell_core::{evaluate_calculator_expr, evaluate_conversion};

use crate::model::{BlockKind, NoteDoc};

/// How Math Notes displays results in the editor (`Format > Math Results`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MathMode {
    #[default]
    Suggest,
    Insert,
    Off,
}

/// Classification of an evaluated Math Notes line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MathEvalKind {
    Calculation,
    Conversion { approximate: bool },
    Variable { name: String },
}

/// Evaluated math line anchored to its block index inside a [`NoteDoc`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MathLineResult {
    pub block_idx: usize,
    pub expression: String,
    pub formatted: String,
    pub kind: MathEvalKind,
}

/// Scans text blocks top-down and evaluates variable assignments and trailing `=` expressions.
pub fn evaluate_note_math(doc: &NoteDoc) -> Vec<MathLineResult> {
    let mut vars: HashMap<String, String> = HashMap::new();
    let mut results = Vec::new();

    for (block_idx, block) in doc.blocks.iter().enumerate() {
        let BlockKind::Text { spans, .. } = &block.kind else {
            continue;
        };
        let line: String = spans.iter().map(|s| s.text.as_str()).collect();
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.contains("==") || trimmed.contains("://") {
            continue;
        }

        // Case 1: Variable definition `name = expr` (possibly ending in `=` to also print value).
        if let Some((lhs, rhs)) = split_assignment(trimmed) {
            let expr = rhs.trim().trim_end_matches('=').trim();
            if !expr.is_empty()
                && let Some((val, _)) = evaluate_single_expression(expr, &vars)
            {
                vars.insert(lhs.to_lowercase(), val.clone());
                if rhs.trim().ends_with('=') {
                    results.push(MathLineResult {
                        block_idx,
                        expression: expr.to_string(),
                        formatted: val,
                        kind: MathEvalKind::Variable {
                            name: lhs.to_string(),
                        },
                    });
                }
                continue;
            }
        }

        // Case 2: Expression ending with `=`.
        if let Some(expr) = trimmed.strip_suffix('=') {
            let expr = expr.trim();
            if let Some((formatted, kind)) = evaluate_single_expression(expr, &vars) {
                results.push(MathLineResult {
                    block_idx,
                    expression: expr.to_string(),
                    formatted,
                    kind,
                });
            }
        }
    }

    results
}

/// Evaluates a single math or conversion expression with optional variable substitution.
pub fn evaluate_single_expression(
    expr: &str,
    vars: &HashMap<String, String>,
) -> Option<(String, MathEvalKind)> {
    let trimmed = expr.trim();
    if trimmed.is_empty() || trimmed.len() > 160 {
        return None;
    }

    // Try pure number assignment target first (so `rent = 2500` stores `2500`).
    if let Ok(num) = trimmed.replace(',', ".").parse::<f64>()
        && num.is_finite()
        && trimmed
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '-' | '+'))
    {
        return Some((format_plain_number(num), MathEvalKind::Calculation));
    }

    let substituted = substitute_vars(trimmed, vars);

    if let Some(val) = evaluate_calculator_expr(&substituted) {
        return Some((val, MathEvalKind::Calculation));
    }
    if let Some(conv) = evaluate_conversion(&substituted) {
        return Some((
            conv.formatted_value,
            MathEvalKind::Conversion {
                approximate: conv.is_approximate,
            },
        ));
    }
    None
}

fn split_assignment(line: &str) -> Option<(&str, &str)> {
    let (lhs, rhs) = line.split_once('=')?;
    let name = lhs.trim();
    if name.is_empty() || name.len() > 32 {
        return None;
    }
    let mut chars = name.chars();
    let first = chars.next()?;
    if !first.is_alphabetic() && first != '_' {
        return None;
    }
    if !chars.all(|c| c.is_alphanumeric() || c == '_') {
        return None;
    }
    // Ignore double-equals or comparison operators.
    if rhs.starts_with('=') {
        return None;
    }
    Some((name, rhs))
}

fn substitute_vars(expr: &str, vars: &HashMap<String, String>) -> String {
    if vars.is_empty() {
        return expr.to_string();
    }
    let mut out = String::with_capacity(expr.len() + 16);
    let mut chars = expr.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        if ch.is_alphabetic() || ch == '_' {
            let mut end = start + ch.len_utf8();
            while let Some(&(next_i, next_c)) = chars.peek() {
                if next_c.is_alphanumeric() || next_c == '_' {
                    end = next_i + next_c.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            let ident = &expr[start..end];
            if let Some(val) = vars.get(&ident.to_lowercase()) {
                out.push_str(val);
            } else {
                out.push_str(ident);
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn format_plain_number(val: f64) -> String {
    let rounded = val.round();
    if (val - rounded).abs() < 1e-9 && val.abs() < 1e15 {
        format!("{}", rounded as i64)
    } else {
        let s = format!("{val:.6}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::plain_text_to_doc;

    #[test]
    fn evaluates_variables_arithmetic_and_unit_conversions() {
        let doc = plain_text_to_doc(
            "Budget\naluguel = 2500\nagua = 180\naluguel + agua =\n30 c to f =\n15% de 200 =",
        );
        let res = evaluate_note_math(&doc);
        assert_eq!(res.len(), 3);
        assert_eq!(res[0].formatted, "2680");
        assert_eq!(res[0].kind, MathEvalKind::Calculation);
        assert_eq!(res[1].formatted, "86 °F");
        assert_eq!(
            res[1].kind,
            MathEvalKind::Conversion { approximate: false }
        );
        assert_eq!(res[2].formatted, "30");
    }

    #[test]
    fn ignores_urls_and_double_equals() {
        let doc = plain_text_to_doc("https://a.com?x=1\na == b\n==highlight==");
        assert!(evaluate_note_math(&doc).is_empty());
    }

    #[test]
    fn handles_division_by_zero_and_self_reference_safely() {
        let doc = plain_text_to_doc("10 / 0 =\nx = x + 1 =\na = 10\nb = a * 3\nb + 5 =");
        let res = evaluate_note_math(&doc);
        // Only `b + 5 = 35` evaluates cleanly without panic or infinite loop.
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].formatted, "35");
    }
}
