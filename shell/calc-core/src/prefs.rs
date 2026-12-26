//! Persisted preferences (`%APPDATA%\MakoShell\calculator.json`) with `#[serde(default)]`
//! compatibility and boundary sanitization.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::decimal::AngleUnit;

pub const PREFS_FILE: &str = "calculator.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalcMode {
    #[default]
    Basic,
    Scientific,
    Programmer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgBase {
    Hex,
    #[default]
    Dec,
    Oct,
    Bin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WordSize {
    W8,
    W16,
    W32,
    #[default]
    W64,
}

impl WordSize {
    pub const fn bits(self) -> u32 {
        match self {
            Self::W8 => 8,
            Self::W16 => 16,
            Self::W32 => 32,
            Self::W64 => 64,
        }
    }

    pub const fn mask(self) -> u64 {
        match self {
            Self::W8 => 0xFF,
            Self::W16 => 0xFFFF,
            Self::W32 => 0xFFFF_FFFF,
            Self::W64 => u64::MAX,
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::W64 => Self::W32,
            Self::W32 => Self::W16,
            Self::W16 => Self::W8,
            Self::W8 => Self::W64,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CharView {
    #[default]
    Off,
    Ascii,
    Unicode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CalculatorPreferences {
    pub mode: CalcMode,
    pub convert_enabled: bool,
    pub convert_category: u8,
    pub convert_from: u8,
    pub convert_to: u8,
    pub history_open: bool,
    pub rpn_enabled: bool,
    pub always_on_top: bool,
    pub angle_unit: AngleUnit,
    pub thousands_separator: bool,
    /// Optional fixed decimal places (`0..=15`); `None` uses automatic precision.
    pub decimal_places: Option<u8>,
    pub prog_base: ProgBase,
    pub prog_word_size: WordSize,
    pub prog_signed: bool,
    pub prog_show_binary: bool,
    pub prog_char_view: CharView,
    pub window_pos: Option<(i32, i32)>,
}

impl Default for CalculatorPreferences {
    fn default() -> Self {
        Self {
            mode: CalcMode::Basic,
            convert_enabled: false,
            convert_category: 0,
            convert_from: 0,
            convert_to: 1,
            history_open: false,
            rpn_enabled: false,
            always_on_top: false,
            angle_unit: AngleUnit::Deg,
            thousands_separator: true,
            decimal_places: None,
            prog_base: ProgBase::Dec,
            prog_word_size: WordSize::W64,
            prog_signed: true,
            prog_show_binary: false,
            prog_char_view: CharView::Off,
            window_pos: None,
        }
    }
}

impl CalculatorPreferences {
    /// Clamps and sanitizes boundary values loaded from disk or older config files.
    pub fn sanitize(&mut self) {
        if let Some(dec) = self.decimal_places.as_mut() {
            *dec = (*dec).min(15);
        }
        if self.mode == CalcMode::Programmer {
            self.rpn_enabled = false;
            self.convert_enabled = false;
        }
        if self.convert_enabled {
            self.rpn_enabled = false;
        }
        if self.convert_category > 14 {
            self.convert_category = 0;
        }
        if let Some((x, y)) = self.window_pos
            && (x.abs() > 32_000 || y.abs() > 32_000)
        {
            self.window_pos = None;
        }
    }

    pub fn from_json(raw: &str) -> Option<Self> {
        let mut prefs: Self = serde_json::from_str(raw).ok()?;
        prefs.sanitize();
        Some(prefs)
    }

    pub fn to_json_pretty(&self) -> Option<String> {
        serde_json::to_string_pretty(self).ok()
    }
}

pub fn load_prefs(path: &Path) -> CalculatorPreferences {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| CalculatorPreferences::from_json(&s))
        .unwrap_or_default()
}

pub fn save_prefs(path: &Path, prefs: &CalculatorPreferences) -> std::io::Result<()> {
    let mut sanitized = prefs.clone();
    sanitized.sanitize();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(&sanitized)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_round_trip_and_sanitize_old_or_invalid_files() {
        let empty = CalculatorPreferences::from_json("{}").unwrap();
        assert_eq!(empty, CalculatorPreferences::default());

        let dirty = CalculatorPreferences::from_json(
            r#"{"mode":"programmer","rpn_enabled":true,"convert_enabled":true,"decimal_places":99,"convert_category":42,"window_pos":[99999,0]}"#,
        )
        .unwrap();
        assert!(!dirty.rpn_enabled);
        assert!(!dirty.convert_enabled);
        assert_eq!(dirty.decimal_places, Some(15));
        assert_eq!(dirty.convert_category, 0);
        assert_eq!(dirty.window_pos, None);

        let prefs = CalculatorPreferences {
            mode: CalcMode::Scientific,
            history_open: true,
            angle_unit: AngleUnit::Rad,
            decimal_places: Some(6),
            window_pos: Some((120, 80)),
            ..Default::default()
        };
        let json = prefs.to_json_pretty().unwrap();
        assert_eq!(CalculatorPreferences::from_json(&json).unwrap(), prefs);
    }
}
