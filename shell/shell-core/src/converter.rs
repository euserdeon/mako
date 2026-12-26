//! Shared pure unit and offline-first currency converter for Spotlight, Mako Notes,
//! and Mako Calculator (`mako-calculator.exe`).
//!
//! All 15 macOS categories and 53 fiat currencies live in `const` tables in `.rdata`
//! (zero heap allocations for definitions, zero network calls, zero idle overhead).

/// Evaluated unit or currency conversion ready for Spotlight display and clipboard copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversionResult {
    /// Formatted result with unit symbol (e.g. `"86 °F"`, `"3.11 mi"`, `"R$ 575.00"`).
    pub formatted_value: String,
    /// Clean copyable string (e.g. `"86 °F"` or `"$100.00"`).
    pub copy_value: String,
    /// Normalized source expression (e.g. `"30 °C → 86 °F"`).
    pub expression: String,
    /// `true` for offline reference-rate currency conversions (displayed with `≈`).
    pub is_approximate: bool,
}

/// All 15 unit categories matching macOS Calculator and `CalculatorStrings::cat_*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum UnitCategory {
    Angle = 0,
    Area = 1,
    Currency = 2,
    Data = 3,
    Energy = 4,
    Force = 5,
    Fuel = 6,
    Length = 7,
    Power = 8,
    Pressure = 9,
    Speed = 10,
    Temperature = 11,
    Time = 12,
    Volume = 13,
    Weight = 14,
}

impl UnitCategory {
    pub const ALL: [Self; 15] = [
        Self::Angle,
        Self::Area,
        Self::Currency,
        Self::Data,
        Self::Energy,
        Self::Force,
        Self::Fuel,
        Self::Length,
        Self::Power,
        Self::Pressure,
        Self::Speed,
        Self::Temperature,
        Self::Time,
        Self::Volume,
        Self::Weight,
    ];

    pub const fn index(self) -> u8 {
        self as u8
    }

    pub const fn from_index(idx: u8) -> Self {
        match idx {
            0 => Self::Angle,
            1 => Self::Area,
            2 => Self::Currency,
            3 => Self::Data,
            4 => Self::Energy,
            5 => Self::Force,
            6 => Self::Fuel,
            7 => Self::Length,
            8 => Self::Power,
            9 => Self::Pressure,
            10 => Self::Speed,
            11 => Self::Temperature,
            12 => Self::Time,
            13 => Self::Volume,
            14 => Self::Weight,
            _ => Self::Length,
        }
    }

    /// Static table of units belonging to this category (lives in `.rdata`).
    pub const fn units(self) -> &'static [UnitSpec] {
        match self {
            Self::Angle => ANGLE_UNITS,
            Self::Area => AREA_UNITS,
            Self::Currency => CURRENCY_UNITS,
            Self::Data => DATA_UNITS,
            Self::Energy => ENERGY_UNITS,
            Self::Force => FORCE_UNITS,
            Self::Fuel => FUEL_UNITS,
            Self::Length => LENGTH_UNITS,
            Self::Power => POWER_UNITS,
            Self::Pressure => PRESSURE_UNITS,
            Self::Speed => SPEED_UNITS,
            Self::Temperature => TEMP_UNITS,
            Self::Time => TIME_UNITS,
            Self::Volume => VOLUME_UNITS,
            Self::Weight => WEIGHT_UNITS,
        }
    }

    /// Sensible default `(from_idx, to_idx)` when opening a category.
    pub const fn default_pair(self) -> (usize, usize) {
        match self {
            Self::Angle => (0, 1),       // ° -> rad
            Self::Area => (2, 6),        // m² -> in²
            Self::Currency => (0, 1),    // USD -> BRL
            Self::Data => (6, 4),        // GB -> MB
            Self::Energy => (3, 5),      // kcal -> kWh
            Self::Force => (0, 3),       // N -> lbf
            Self::Fuel => (0, 1),        // km/L -> L/100km
            Self::Length => (5, 9),      // km -> mi
            Self::Power => (1, 3),       // kW -> hp
            Self::Pressure => (3, 6),    // bar -> psi
            Self::Speed => (1, 2),       // km/h -> mph
            Self::Temperature => (0, 1), // °C -> °F
            Self::Time => (5, 4),        // h -> min
            Self::Volume => (2, 10),     // L -> gal US
            Self::Weight => (3, 6),      // kg -> lb
        }
    }
}

/// Static metadata for one unit in `.rdata`.
///
/// For linear categories, `to_base` converts `1 unit -> base unit`.
/// For `Currency`, `to_base` is `USD per 1 unit` (offline reference rate).
/// For `Temperature` and `Fuel`, special affine/inverse formulas run instead.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UnitSpec {
    pub code: &'static str,
    pub symbol: &'static str,
    pub to_base: f64,
    pub currency_prefix: Option<&'static str>,
}

const ANGLE_UNITS: &[UnitSpec] = &[
    UnitSpec { code: "deg", symbol: "°", to_base: 1.0, currency_prefix: None },
    UnitSpec { code: "rad", symbol: "rad", to_base: 180.0 / core::f64::consts::PI, currency_prefix: None },
    UnitSpec { code: "grad", symbol: "grad", to_base: 0.9, currency_prefix: None },
    UnitSpec { code: "arcmin", symbol: "arcmin", to_base: 1.0 / 60.0, currency_prefix: None },
    UnitSpec { code: "arcsec", symbol: "arcsec", to_base: 1.0 / 3600.0, currency_prefix: None },
    UnitSpec { code: "rev", symbol: "rev", to_base: 360.0, currency_prefix: None },
];

const AREA_UNITS: &[UnitSpec] = &[
    UnitSpec { code: "mm2", symbol: "mm²", to_base: 1e-6, currency_prefix: None },
    UnitSpec { code: "cm2", symbol: "cm²", to_base: 1e-4, currency_prefix: None },
    UnitSpec { code: "m2", symbol: "m²", to_base: 1.0, currency_prefix: None },
    UnitSpec { code: "ha", symbol: "ha", to_base: 10_000.0, currency_prefix: None },
    UnitSpec { code: "km2", symbol: "km²", to_base: 1_000_000.0, currency_prefix: None },
    UnitSpec { code: "in2", symbol: "in²", to_base: 0.000_645_16, currency_prefix: None },
    UnitSpec { code: "ft2", symbol: "ft²", to_base: 0.092_903_04, currency_prefix: None },
    UnitSpec { code: "yd2", symbol: "yd²", to_base: 0.836_127_36, currency_prefix: None },
    UnitSpec { code: "acre", symbol: "acre", to_base: 4_046.856_422_4, currency_prefix: None },
    UnitSpec { code: "mi2", symbol: "mi²", to_base: 2_589_988.110_336, currency_prefix: None },
];

/// 53 fiat currencies relative to USD (offline fallback rates; refreshed on demand via WinHTTP).
const CURRENCY_UNITS: &[UnitSpec] = &[
    UnitSpec { code: "USD", symbol: "USD", to_base: 1.0, currency_prefix: Some("$") },
    UnitSpec { code: "BRL", symbol: "BRL", to_base: 1.0 / 5.75, currency_prefix: Some("R$ ") },
    UnitSpec { code: "EUR", symbol: "EUR", to_base: 1.08, currency_prefix: Some("€") },
    UnitSpec { code: "GBP", symbol: "GBP", to_base: 1.27, currency_prefix: Some("£") },
    UnitSpec { code: "JPY", symbol: "JPY", to_base: 1.0 / 152.0, currency_prefix: Some("¥") },
    UnitSpec { code: "CAD", symbol: "CAD", to_base: 1.0 / 1.38, currency_prefix: None },
    UnitSpec { code: "AUD", symbol: "AUD", to_base: 1.0 / 1.53, currency_prefix: None },
    UnitSpec { code: "CHF", symbol: "CHF", to_base: 1.13, currency_prefix: None },
    UnitSpec { code: "CNY", symbol: "CNY", to_base: 1.0 / 7.25, currency_prefix: None },
    UnitSpec { code: "ARS", symbol: "ARS", to_base: 1.0 / 1050.0, currency_prefix: None },
    UnitSpec { code: "MXN", symbol: "MXN", to_base: 1.0 / 20.0, currency_prefix: None },
    UnitSpec { code: "INR", symbol: "INR", to_base: 1.0 / 84.5, currency_prefix: None },
    UnitSpec { code: "KRW", symbol: "KRW", to_base: 1.0 / 1390.0, currency_prefix: None },
    UnitSpec { code: "SEK", symbol: "SEK", to_base: 1.0 / 10.9, currency_prefix: None },
    UnitSpec { code: "NOK", symbol: "NOK", to_base: 1.0 / 11.0, currency_prefix: None },
    UnitSpec { code: "DKK", symbol: "DKK", to_base: 1.0 / 6.9, currency_prefix: None },
    UnitSpec { code: "NZD", symbol: "NZD", to_base: 1.0 / 1.69, currency_prefix: None },
    UnitSpec { code: "SGD", symbol: "SGD", to_base: 1.0 / 1.34, currency_prefix: None },
    UnitSpec { code: "HKD", symbol: "HKD", to_base: 1.0 / 7.78, currency_prefix: None },
    UnitSpec { code: "PLN", symbol: "PLN", to_base: 1.0 / 4.05, currency_prefix: None },
    UnitSpec { code: "CZK", symbol: "CZK", to_base: 1.0 / 23.4, currency_prefix: None },
    UnitSpec { code: "HUF", symbol: "HUF", to_base: 1.0 / 380.0, currency_prefix: None },
    UnitSpec { code: "RON", symbol: "RON", to_base: 1.0 / 4.6, currency_prefix: None },
    UnitSpec { code: "TRY", symbol: "TRY", to_base: 1.0 / 34.5, currency_prefix: None },
    UnitSpec { code: "ZAR", symbol: "ZAR", to_base: 1.0 / 18.0, currency_prefix: None },
    UnitSpec { code: "ILS", symbol: "ILS", to_base: 1.0 / 3.7, currency_prefix: None },
    UnitSpec { code: "AED", symbol: "AED", to_base: 1.0 / 3.6725, currency_prefix: None },
    UnitSpec { code: "SAR", symbol: "SAR", to_base: 1.0 / 3.75, currency_prefix: None },
    UnitSpec { code: "CLP", symbol: "CLP", to_base: 1.0 / 970.0, currency_prefix: None },
    UnitSpec { code: "COP", symbol: "COP", to_base: 1.0 / 4350.0, currency_prefix: None },
    UnitSpec { code: "PEN", symbol: "PEN", to_base: 1.0 / 3.75, currency_prefix: None },
    UnitSpec { code: "UYU", symbol: "UYU", to_base: 1.0 / 42.0, currency_prefix: None },
    UnitSpec { code: "BOB", symbol: "BOB", to_base: 1.0 / 6.91, currency_prefix: None },
    UnitSpec { code: "PYG", symbol: "PYG", to_base: 1.0 / 7800.0, currency_prefix: None },
    UnitSpec { code: "THB", symbol: "THB", to_base: 1.0 / 34.5, currency_prefix: None },
    UnitSpec { code: "MYR", symbol: "MYR", to_base: 1.0 / 4.45, currency_prefix: None },
    UnitSpec { code: "IDR", symbol: "IDR", to_base: 1.0 / 15_900.0, currency_prefix: None },
    UnitSpec { code: "PHP", symbol: "PHP", to_base: 1.0 / 58.5, currency_prefix: None },
    UnitSpec { code: "VND", symbol: "VND", to_base: 1.0 / 25_400.0, currency_prefix: None },
    UnitSpec { code: "TWD", symbol: "TWD", to_base: 1.0 / 32.5, currency_prefix: None },
    UnitSpec { code: "RUB", symbol: "RUB", to_base: 1.0 / 100.0, currency_prefix: None },
    UnitSpec { code: "UAH", symbol: "UAH", to_base: 1.0 / 41.3, currency_prefix: None },
    UnitSpec { code: "EGP", symbol: "EGP", to_base: 1.0 / 49.5, currency_prefix: None },
    UnitSpec { code: "NGN", symbol: "NGN", to_base: 1.0 / 1650.0, currency_prefix: None },
    UnitSpec { code: "KES", symbol: "KES", to_base: 1.0 / 129.0, currency_prefix: None },
    UnitSpec { code: "MAD", symbol: "MAD", to_base: 1.0 / 10.0, currency_prefix: None },
    UnitSpec { code: "BGN", symbol: "BGN", to_base: 1.0 / 1.81, currency_prefix: None },
    UnitSpec { code: "ISK", symbol: "ISK", to_base: 1.0 / 138.0, currency_prefix: None },
    UnitSpec { code: "HRK", symbol: "HRK", to_base: 1.0 / 6.97, currency_prefix: None },
    UnitSpec { code: "QAR", symbol: "QAR", to_base: 1.0 / 3.64, currency_prefix: None },
    UnitSpec { code: "KWD", symbol: "KWD", to_base: 3.25, currency_prefix: None },
    UnitSpec { code: "BHD", symbol: "BHD", to_base: 2.65, currency_prefix: None },
    UnitSpec { code: "PKR", symbol: "PKR", to_base: 1.0 / 278.0, currency_prefix: None },
];

const DATA_UNITS: &[UnitSpec] = &[
    UnitSpec { code: "bit", symbol: "bit", to_base: 0.125, currency_prefix: None },
    UnitSpec { code: "B", symbol: "B", to_base: 1.0, currency_prefix: None },
    UnitSpec { code: "KB", symbol: "KB", to_base: 1024.0, currency_prefix: None },
    UnitSpec { code: "KiB", symbol: "KiB", to_base: 1024.0, currency_prefix: None },
    UnitSpec { code: "MB", symbol: "MB", to_base: 1024.0 * 1024.0, currency_prefix: None },
    UnitSpec { code: "MiB", symbol: "MiB", to_base: 1024.0 * 1024.0, currency_prefix: None },
    UnitSpec { code: "GB", symbol: "GB", to_base: 1024.0 * 1024.0 * 1024.0, currency_prefix: None },
    UnitSpec { code: "GiB", symbol: "GiB", to_base: 1024.0 * 1024.0 * 1024.0, currency_prefix: None },
    UnitSpec { code: "TB", symbol: "TB", to_base: 1024.0 * 1024.0 * 1024.0 * 1024.0, currency_prefix: None },
    UnitSpec { code: "TiB", symbol: "TiB", to_base: 1024.0 * 1024.0 * 1024.0 * 1024.0, currency_prefix: None },
    UnitSpec { code: "PB", symbol: "PB", to_base: 1024.0 * 1024.0 * 1024.0 * 1024.0 * 1024.0, currency_prefix: None },
    UnitSpec { code: "PiB", symbol: "PiB", to_base: 1024.0 * 1024.0 * 1024.0 * 1024.0 * 1024.0, currency_prefix: None },
];

const ENERGY_UNITS: &[UnitSpec] = &[
    UnitSpec { code: "J", symbol: "J", to_base: 1.0, currency_prefix: None },
    UnitSpec { code: "kJ", symbol: "kJ", to_base: 1_000.0, currency_prefix: None },
    UnitSpec { code: "cal", symbol: "cal", to_base: 4.184, currency_prefix: None },
    UnitSpec { code: "kcal", symbol: "kcal", to_base: 4_184.0, currency_prefix: None },
    UnitSpec { code: "Wh", symbol: "Wh", to_base: 3_600.0, currency_prefix: None },
    UnitSpec { code: "kWh", symbol: "kWh", to_base: 3_600_000.0, currency_prefix: None },
    UnitSpec { code: "BTU", symbol: "BTU", to_base: 1_055.055_852_62, currency_prefix: None },
    UnitSpec { code: "eV", symbol: "eV", to_base: 1.602_176_634e-19, currency_prefix: None },
];

const FORCE_UNITS: &[UnitSpec] = &[
    UnitSpec { code: "N", symbol: "N", to_base: 1.0, currency_prefix: None },
    UnitSpec { code: "kN", symbol: "kN", to_base: 1_000.0, currency_prefix: None },
    UnitSpec { code: "kgf", symbol: "kgf", to_base: 9.806_65, currency_prefix: None },
    UnitSpec { code: "lbf", symbol: "lbf", to_base: 4.448_221_615_260_5, currency_prefix: None },
    UnitSpec { code: "dyn", symbol: "dyn", to_base: 1e-5, currency_prefix: None },
];

// Fuel uses special inverse conversion for `L/100km` (base: `km/L`).
const FUEL_UNITS: &[UnitSpec] = &[
    UnitSpec { code: "km_l", symbol: "km/L", to_base: 1.0, currency_prefix: None },
    UnitSpec { code: "l_100km", symbol: "L/100km", to_base: -1.0, currency_prefix: None },
    UnitSpec { code: "mpg_us", symbol: "mpg US", to_base: 0.425_143_707, currency_prefix: None },
    UnitSpec { code: "mpg_uk", symbol: "mpg UK", to_base: 0.354_006_19, currency_prefix: None },
];

const LENGTH_UNITS: &[UnitSpec] = &[
    UnitSpec { code: "nm", symbol: "nm", to_base: 1e-9, currency_prefix: None },
    UnitSpec { code: "um", symbol: "µm", to_base: 1e-6, currency_prefix: None },
    UnitSpec { code: "mm", symbol: "mm", to_base: 0.001, currency_prefix: None },
    UnitSpec { code: "cm", symbol: "cm", to_base: 0.01, currency_prefix: None },
    UnitSpec { code: "m", symbol: "m", to_base: 1.0, currency_prefix: None },
    UnitSpec { code: "km", symbol: "km", to_base: 1_000.0, currency_prefix: None },
    UnitSpec { code: "in", symbol: "in", to_base: 0.0254, currency_prefix: None },
    UnitSpec { code: "ft", symbol: "ft", to_base: 0.3048, currency_prefix: None },
    UnitSpec { code: "yd", symbol: "yd", to_base: 0.9144, currency_prefix: None },
    UnitSpec { code: "mi", symbol: "mi", to_base: 1_609.344, currency_prefix: None },
    UnitSpec { code: "nmi", symbol: "nmi", to_base: 1_852.0, currency_prefix: None },
];

const POWER_UNITS: &[UnitSpec] = &[
    UnitSpec { code: "W", symbol: "W", to_base: 1.0, currency_prefix: None },
    UnitSpec { code: "kW", symbol: "kW", to_base: 1_000.0, currency_prefix: None },
    UnitSpec { code: "MW", symbol: "MW", to_base: 1_000_000.0, currency_prefix: None },
    UnitSpec { code: "hp", symbol: "hp", to_base: 745.699_871_582_270_2, currency_prefix: None },
    UnitSpec { code: "cv", symbol: "cv", to_base: 735.498_75, currency_prefix: None },
    UnitSpec { code: "BTU/h", symbol: "BTU/h", to_base: 0.293_071_07, currency_prefix: None },
];

const PRESSURE_UNITS: &[UnitSpec] = &[
    UnitSpec { code: "Pa", symbol: "Pa", to_base: 1.0, currency_prefix: None },
    UnitSpec { code: "kPa", symbol: "kPa", to_base: 1_000.0, currency_prefix: None },
    UnitSpec { code: "hPa", symbol: "hPa", to_base: 100.0, currency_prefix: None },
    UnitSpec { code: "bar", symbol: "bar", to_base: 100_000.0, currency_prefix: None },
    UnitSpec { code: "mbar", symbol: "mbar", to_base: 100.0, currency_prefix: None },
    UnitSpec { code: "atm", symbol: "atm", to_base: 101_325.0, currency_prefix: None },
    UnitSpec { code: "psi", symbol: "psi", to_base: 6_894.757_293_168, currency_prefix: None },
    UnitSpec { code: "mmHg", symbol: "mmHg", to_base: 133.322_387_415, currency_prefix: None },
];

const SPEED_UNITS: &[UnitSpec] = &[
    UnitSpec { code: "m/s", symbol: "m/s", to_base: 1.0, currency_prefix: None },
    UnitSpec { code: "km/h", symbol: "km/h", to_base: 1.0 / 3.6, currency_prefix: None },
    UnitSpec { code: "mph", symbol: "mph", to_base: 0.44704, currency_prefix: None },
    UnitSpec { code: "kn", symbol: "kn", to_base: 1852.0 / 3600.0, currency_prefix: None },
    UnitSpec { code: "Mach", symbol: "Mach", to_base: 340.29, currency_prefix: None },
];

const TEMP_UNITS: &[UnitSpec] = &[
    UnitSpec { code: "C", symbol: "°C", to_base: 1.0, currency_prefix: None },
    UnitSpec { code: "F", symbol: "°F", to_base: 1.0, currency_prefix: None },
    UnitSpec { code: "K", symbol: "K", to_base: 1.0, currency_prefix: None },
];

const TIME_UNITS: &[UnitSpec] = &[
    UnitSpec { code: "ns", symbol: "ns", to_base: 1e-9, currency_prefix: None },
    UnitSpec { code: "us", symbol: "µs", to_base: 1e-6, currency_prefix: None },
    UnitSpec { code: "ms", symbol: "ms", to_base: 0.001, currency_prefix: None },
    UnitSpec { code: "s", symbol: "s", to_base: 1.0, currency_prefix: None },
    UnitSpec { code: "min", symbol: "min", to_base: 60.0, currency_prefix: None },
    UnitSpec { code: "h", symbol: "h", to_base: 3_600.0, currency_prefix: None },
    UnitSpec { code: "d", symbol: "d", to_base: 86_400.0, currency_prefix: None },
    UnitSpec { code: "wk", symbol: "wk", to_base: 604_800.0, currency_prefix: None },
    UnitSpec { code: "mo", symbol: "mo", to_base: 2_629_746.0, currency_prefix: None },
    UnitSpec { code: "yr", symbol: "yr", to_base: 31_556_952.0, currency_prefix: None },
];

const VOLUME_UNITS: &[UnitSpec] = &[
    UnitSpec { code: "mL", symbol: "mL", to_base: 0.001, currency_prefix: None },
    UnitSpec { code: "cL", symbol: "cL", to_base: 0.01, currency_prefix: None },
    UnitSpec { code: "L", symbol: "L", to_base: 1.0, currency_prefix: None },
    UnitSpec { code: "m3", symbol: "m³", to_base: 1_000.0, currency_prefix: None },
    UnitSpec { code: "tsp", symbol: "tsp", to_base: 0.004_928_921_593_75, currency_prefix: None },
    UnitSpec { code: "tbsp", symbol: "tbsp", to_base: 0.014_786_764_781_25, currency_prefix: None },
    UnitSpec { code: "fl_oz", symbol: "fl oz", to_base: 0.029_573_529_562_5, currency_prefix: None },
    UnitSpec { code: "cup", symbol: "cup", to_base: 0.236_588_236_5, currency_prefix: None },
    UnitSpec { code: "pt", symbol: "pt", to_base: 0.473_176_473, currency_prefix: None },
    UnitSpec { code: "qt", symbol: "qt", to_base: 0.946_352_946, currency_prefix: None },
    UnitSpec { code: "gal_us", symbol: "gal US", to_base: 3.785_411_784, currency_prefix: None },
    UnitSpec { code: "gal_uk", symbol: "gal UK", to_base: 4.546_09, currency_prefix: None },
];

const WEIGHT_UNITS: &[UnitSpec] = &[
    UnitSpec { code: "ug", symbol: "µg", to_base: 1e-9, currency_prefix: None },
    UnitSpec { code: "mg", symbol: "mg", to_base: 1e-6, currency_prefix: None },
    UnitSpec { code: "g", symbol: "g", to_base: 0.001, currency_prefix: None },
    UnitSpec { code: "kg", symbol: "kg", to_base: 1.0, currency_prefix: None },
    UnitSpec { code: "t", symbol: "t", to_base: 1_000.0, currency_prefix: None },
    UnitSpec { code: "oz", symbol: "oz", to_base: 0.028_349_523_125, currency_prefix: None },
    UnitSpec { code: "lb", symbol: "lb", to_base: 0.453_592_37, currency_prefix: None },
    UnitSpec { code: "st", symbol: "st", to_base: 6.350_293_18, currency_prefix: None },
];

/// Optional lookup mapping an ISO currency code (e.g. `"BRL"`) to `USD per 1 unit`.
pub type CurrencyRateLookup<'a> = &'a dyn Fn(&str) -> Option<f64>;

/// Converts `value` between unit indices inside `category`, optionally overriding currency
/// USD-per-unit factors via `rate_usd_per_unit(code)`.
pub fn convert_by_index(
    category: UnitCategory,
    from_idx: usize,
    to_idx: usize,
    value: f64,
    rate_usd_per_unit: Option<CurrencyRateLookup<'_>>,
) -> Option<f64> {
    if !value.is_finite() {
        return None;
    }
    let units = category.units();
    let from = *units.get(from_idx)?;
    let to = *units.get(to_idx)?;
    if from_idx == to_idx {
        return Some(value);
    }
    match category {
        UnitCategory::Temperature => {
            let celsius = match from.code {
                "C" => value,
                "F" => (value - 32.0) * 5.0 / 9.0,
                "K" => value - 273.15,
                _ => return None,
            };
            let out = match to.code {
                "C" => celsius,
                "F" => celsius * 9.0 / 5.0 + 32.0,
                "K" => celsius + 273.15,
                _ => return None,
            };
            out.is_finite().then_some(out)
        }
        UnitCategory::Fuel => {
            // Convert any fuel economy metric to canonical `km/L`, guarding <= 0 for L/100km.
            let km_per_l = if from.code == "l_100km" {
                if value <= 0.0 {
                    return None;
                }
                100.0 / value
            } else {
                value * from.to_base
            };
            let out = if to.code == "l_100km" {
                if km_per_l <= 0.0 {
                    return None;
                }
                100.0 / km_per_l
            } else {
                km_per_l / to.to_base
            };
            out.is_finite().then_some(out)
        }
        UnitCategory::Currency => {
            let from_rate = rate_usd_per_unit
                .and_then(|f| f(from.code))
                .filter(|r| r.is_finite() && *r > 0.0)
                .unwrap_or(from.to_base);
            let to_rate = rate_usd_per_unit
                .and_then(|f| f(to.code))
                .filter(|r| r.is_finite() && *r > 0.0)
                .unwrap_or(to.to_base);
            let out = value * from_rate / to_rate;
            out.is_finite().then_some(out)
        }
        _ => {
            let out = value * from.to_base / to.to_base;
            out.is_finite().then_some(out)
        }
    }
}

/// Finds `(category, unit_index)` for a natural-language token (EN / PT-BR symbols and words).
fn parse_unit(token: &str) -> Option<(UnitCategory, usize)> {
    let norm = token
        .trim()
        .trim_end_matches('.')
        .to_lowercase()
        .replace(['°', 'º'], "");
    let code = match norm.as_str() {
        // Angle
        "deg" | "degree" | "degrees" | "grau" | "graus" => return find_code(UnitCategory::Angle, "deg"),
        "rad" | "radian" | "radians" | "radiano" | "radianos" => return find_code(UnitCategory::Angle, "rad"),
        "grad" | "gon" => return find_code(UnitCategory::Angle, "grad"),
        "arcmin" => return find_code(UnitCategory::Angle, "arcmin"),
        "arcsec" => return find_code(UnitCategory::Angle, "arcsec"),
        "rev" => return find_code(UnitCategory::Angle, "rev"),
        // Area
        "mm2" | "mm²" => return find_code(UnitCategory::Area, "mm2"),
        "cm2" | "cm²" => return find_code(UnitCategory::Area, "cm2"),
        "m2" | "m²" => return find_code(UnitCategory::Area, "m2"),
        "ha" | "hectare" | "hectares" => return find_code(UnitCategory::Area, "ha"),
        "km2" | "km²" => return find_code(UnitCategory::Area, "km2"),
        "in2" | "in²" => return find_code(UnitCategory::Area, "in2"),
        "ft2" | "ft²" => return find_code(UnitCategory::Area, "ft2"),
        "yd2" | "yd²" => return find_code(UnitCategory::Area, "yd2"),
        "acre" | "acres" => return find_code(UnitCategory::Area, "acre"),
        "mi2" | "mi²" => return find_code(UnitCategory::Area, "mi2"),
        // Temperature
        "c" | "celsius" | "centigrade" => return find_code(UnitCategory::Temperature, "C"),
        "f" | "fahrenheit" => return find_code(UnitCategory::Temperature, "F"),
        "k" | "kelvin" => return find_code(UnitCategory::Temperature, "K"),
        // Length
        "nm" => return find_code(UnitCategory::Length, "nm"),
        "um" | "µm" | "μm" => return find_code(UnitCategory::Length, "um"),
        "mm" | "millimeter" | "millimeters" | "milimetro" | "milimetros" | "milímetro" | "milímetros" => {
            return find_code(UnitCategory::Length, "mm");
        }
        "cm" | "centimeter" | "centimeters" | "centimetro" | "centimetros" | "centímetro" | "centímetros" => {
            return find_code(UnitCategory::Length, "cm");
        }
        "m" | "meter" | "meters" | "metro" | "metros" => return find_code(UnitCategory::Length, "m"),
        "km" | "kilometer" | "kilometers" | "quilometro" | "quilometros" | "quilômetro" | "quilômetros" => {
            return find_code(UnitCategory::Length, "km");
        }
        "in" | "inch" | "inches" | "pol" | "polegada" | "polegadas" => {
            return find_code(UnitCategory::Length, "in");
        }
        "ft" | "foot" | "feet" | "pe" | "pes" | "pé" | "pés" => return find_code(UnitCategory::Length, "ft"),
        "yd" | "yard" | "yards" | "jarda" | "jardas" => return find_code(UnitCategory::Length, "yd"),
        "mi" | "mile" | "miles" | "milha" | "milhas" => return find_code(UnitCategory::Length, "mi"),
        "nmi" => return find_code(UnitCategory::Length, "nmi"),
        // Weight & Mass
        "ug" | "µg" | "μg" => return find_code(UnitCategory::Weight, "ug"),
        "mg" | "milligram" | "milligrams" | "miligrama" | "miligramas" => {
            return find_code(UnitCategory::Weight, "mg");
        }
        "g" | "gram" | "grams" | "grama" | "gramas" => return find_code(UnitCategory::Weight, "g"),
        "kg" | "kilo" | "kilos" | "kilogram" | "kilograms" | "quilo" | "quilos" => {
            return find_code(UnitCategory::Weight, "kg");
        }
        "t" | "ton" | "tonne" | "tonnes" | "tonelada" | "toneladas" => {
            return find_code(UnitCategory::Weight, "t");
        }
        "oz" | "ounce" | "ounces" | "onca" | "oncas" | "onça" | "onças" => {
            return find_code(UnitCategory::Weight, "oz");
        }
        "lb" | "lbs" | "pound" | "pounds" | "libra" | "libras" => {
            return find_code(UnitCategory::Weight, "lb");
        }
        "st" | "stone" => return find_code(UnitCategory::Weight, "st"),
        // Data
        "bit" | "bits" => return find_code(UnitCategory::Data, "bit"),
        "b" | "byte" | "bytes" => return find_code(UnitCategory::Data, "B"),
        "kb" | "kilobyte" | "kilobytes" => return find_code(UnitCategory::Data, "KB"),
        "kib" => return find_code(UnitCategory::Data, "KiB"),
        "mb" | "megabyte" | "megabytes" => return find_code(UnitCategory::Data, "MB"),
        "mib" => return find_code(UnitCategory::Data, "MiB"),
        "gb" | "gigabyte" | "gigabytes" => return find_code(UnitCategory::Data, "GB"),
        "gib" => return find_code(UnitCategory::Data, "GiB"),
        "tb" | "terabyte" | "terabytes" => return find_code(UnitCategory::Data, "TB"),
        "tib" => return find_code(UnitCategory::Data, "TiB"),
        "pb" | "petabyte" | "petabytes" => return find_code(UnitCategory::Data, "PB"),
        "pib" => return find_code(UnitCategory::Data, "PiB"),
        // Energy
        "j" | "joule" | "joules" => return find_code(UnitCategory::Energy, "J"),
        "kj" => return find_code(UnitCategory::Energy, "kJ"),
        "cal" => return find_code(UnitCategory::Energy, "cal"),
        "kcal" => return find_code(UnitCategory::Energy, "kcal"),
        "wh" => return find_code(UnitCategory::Energy, "Wh"),
        "kwh" => return find_code(UnitCategory::Energy, "kWh"),
        "btu" => return find_code(UnitCategory::Energy, "BTU"),
        "ev" => return find_code(UnitCategory::Energy, "eV"),
        // Force
        "n" | "newton" | "newtons" => return find_code(UnitCategory::Force, "N"),
        "kn" => return find_code(UnitCategory::Force, "kN"),
        "kgf" => return find_code(UnitCategory::Force, "kgf"),
        "lbf" => return find_code(UnitCategory::Force, "lbf"),
        "dyn" => return find_code(UnitCategory::Force, "dyn"),
        // Fuel
        "km/l" | "kml" => return find_code(UnitCategory::Fuel, "km_l"),
        "l/100km" | "l100km" => return find_code(UnitCategory::Fuel, "l_100km"),
        "mpg" => return find_code(UnitCategory::Fuel, "mpg_us"),
        // Power
        "w" | "watt" | "watts" => return find_code(UnitCategory::Power, "W"),
        "kw" => return find_code(UnitCategory::Power, "kW"),
        "mw" => return find_code(UnitCategory::Power, "MW"),
        "hp" => return find_code(UnitCategory::Power, "hp"),
        "cv" => return find_code(UnitCategory::Power, "cv"),
        "btu/h" => return find_code(UnitCategory::Power, "BTU/h"),
        // Pressure
        "pa" | "pascal" => return find_code(UnitCategory::Pressure, "Pa"),
        "kpa" => return find_code(UnitCategory::Pressure, "kPa"),
        "hpa" => return find_code(UnitCategory::Pressure, "hPa"),
        "bar" => return find_code(UnitCategory::Pressure, "bar"),
        "mbar" => return find_code(UnitCategory::Pressure, "mbar"),
        "atm" => return find_code(UnitCategory::Pressure, "atm"),
        "psi" => return find_code(UnitCategory::Pressure, "psi"),
        "mmhg" => return find_code(UnitCategory::Pressure, "mmHg"),
        // Speed
        "m/s" | "mps" => return find_code(UnitCategory::Speed, "m/s"),
        "km/h" | "kmh" | "kph" => return find_code(UnitCategory::Speed, "km/h"),
        "mph" | "mi/h" => return find_code(UnitCategory::Speed, "mph"),
        "kt" | "kts" | "knot" | "knots" | "nos" | "nós" => return find_code(UnitCategory::Speed, "kn"),
        "mach" => return find_code(UnitCategory::Speed, "Mach"),
        // Time
        "ns" => return find_code(UnitCategory::Time, "ns"),
        "us" | "µs" | "μs" => return find_code(UnitCategory::Time, "us"),
        "ms" | "millis" | "millisecond" | "milliseconds" => return find_code(UnitCategory::Time, "ms"),
        "s" | "sec" | "secs" | "seg" | "segs" | "second" | "seconds" | "segundo" | "segundos" => {
            return find_code(UnitCategory::Time, "s");
        }
        "min" | "mins" | "minute" | "minutes" | "minuto" | "minutos" => {
            return find_code(UnitCategory::Time, "min");
        }
        "h" | "hr" | "hrs" | "hour" | "hours" | "hora" | "horas" => {
            return find_code(UnitCategory::Time, "h");
        }
        "d" | "day" | "days" | "dia" | "dias" => return find_code(UnitCategory::Time, "d"),
        "wk" | "wks" | "week" | "weeks" | "semana" | "semanas" => {
            return find_code(UnitCategory::Time, "wk");
        }
        "mo" | "month" | "months" | "mes" | "mês" | "meses" => {
            return find_code(UnitCategory::Time, "mo");
        }
        "yr" | "year" | "years" | "ano" | "anos" => return find_code(UnitCategory::Time, "yr"),
        // Volume
        "ml" | "milliliter" | "milliliters" | "mililitro" | "mililitros" => {
            return find_code(UnitCategory::Volume, "mL");
        }
        "cl" => return find_code(UnitCategory::Volume, "cL"),
        "l" | "liter" | "liters" | "litre" | "litres" | "litro" | "litros" => {
            return find_code(UnitCategory::Volume, "L");
        }
        "m3" | "m³" => return find_code(UnitCategory::Volume, "m3"),
        "tsp" => return find_code(UnitCategory::Volume, "tsp"),
        "tbsp" => return find_code(UnitCategory::Volume, "tbsp"),
        "floz" | "fl_oz" => return find_code(UnitCategory::Volume, "fl_oz"),
        "cup" | "cups" | "xicara" | "xicaras" | "xícara" | "xícaras" => {
            return find_code(UnitCategory::Volume, "cup");
        }
        "pt" | "pint" | "pints" => return find_code(UnitCategory::Volume, "pt"),
        "qt" | "quart" | "quarts" => return find_code(UnitCategory::Volume, "qt"),
        "gal" | "gallon" | "gallons" | "galao" | "galão" | "galoes" | "galões" => {
            return find_code(UnitCategory::Volume, "gal_us");
        }
        // Common currency symbols & aliases
        "$" | "us$" | "dollar" | "dollars" | "dolar" | "dolares" | "dólar" | "dólares" => "USD",
        "r$" | "real" | "reais" => "BRL",
        "€" | "euro" | "euros" => "EUR",
        "£" => "GBP",
        "¥" | "yen" | "iene" | "ienes" => "JPY",
        other => {
            let upper = other.to_ascii_uppercase();
            if upper.len() == 3
                && let Some(idx) = CURRENCY_UNITS.iter().position(|u| u.code == upper)
            {
                return Some((UnitCategory::Currency, idx));
            }
            return None;
        }
    };
    find_code(UnitCategory::Currency, code)
}

fn find_code(cat: UnitCategory, code: &str) -> Option<(UnitCategory, usize)> {
    cat.units()
        .iter()
        .position(|u| u.code == code)
        .map(|i| (cat, i))
}

fn format_number(val: f64, currency: bool) -> String {
    if currency {
        return format!("{val:.2}");
    }
    let abs = val.abs();
    let raw = if abs == 0.0 {
        "0".to_string()
    } else if abs >= 1000.0 {
        format!("{val:.2}")
    } else if abs >= 1.0 {
        format!("{val:.4}")
    } else {
        format!("{val:.6}")
    };
    if raw.contains('.') {
        raw.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        raw
    }
}

fn format_with_unit(val: f64, cat: UnitCategory, spec: UnitSpec) -> String {
    let is_currency = cat == UnitCategory::Currency;
    let num = format_number(val, is_currency);
    if is_currency && let Some(prefix) = spec.currency_prefix {
        return format!("{prefix}{num}");
    }
    format!("{num} {}", spec.symbol)
}

fn parse_number_and_inline_unit(raw: &str) -> Option<(f64, Option<&str>)> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    for (prefix, sym) in [
        ("r$", "r$"),
        ("R$", "r$"),
        ("us$", "usd"),
        ("US$", "usd"),
        ("$", "$"),
        ("€", "€"),
        ("£", "£"),
        ("¥", "¥"),
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            let num_str = rest.trim().replace(',', ".");
            if let Ok(v) = num_str.parse::<f64>()
                && v.is_finite()
            {
                return Some((v, Some(sym)));
            }
        }
    }
    let mut split_at = 0usize;
    let mut seen_digit = false;
    let mut seen_dot = false;
    for (idx, ch) in s.char_indices() {
        if idx == 0 && (ch == '-' || ch == '+') {
            split_at = idx + ch.len_utf8();
        } else if ch.is_ascii_digit() {
            seen_digit = true;
            split_at = idx + ch.len_utf8();
        } else if (ch == '.' || ch == ',') && !seen_dot {
            seen_dot = true;
            split_at = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    if !seen_digit {
        return None;
    }
    let num_part = s[..split_at].replace(',', ".");
    let value = num_part.parse::<f64>().ok().filter(|v| v.is_finite())?;
    let unit_tail = s[split_at..].trim();
    let inline = (!unit_tail.is_empty()).then_some(unit_tail);
    Some((value, inline))
}

fn is_connector(tok: &str) -> bool {
    matches!(
        tok.to_lowercase().as_str(),
        "to" | "in" | "into" | "as" | "em" | "para" | "pra" | "->" | "=>" | "="
    )
}

/// Evaluates a unit or currency conversion query (e.g. `"30 c to f"`, `"100 usd to brl"`).
/// Returns `None` for non-conversion queries so normal search and math stay unaffected.
pub fn evaluate_conversion(query: &str) -> Option<ConversionResult> {
    let trimmed = query.trim();
    if trimmed.len() < 4 || trimmed.len() > 64 {
        return None;
    }
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    if tokens.len() < 2 || tokens.len() > 5 {
        return None;
    }

    let (value, (from_cat, from_idx), rest) = if let Some((v, Some(inline))) =
        parse_number_and_inline_unit(tokens[0])
    {
        (v, parse_unit(inline)?, &tokens[1..])
    } else if tokens.len() >= 3
        && let Some((cat, idx)) = parse_unit(tokens[0])
        && cat == UnitCategory::Currency
        && let Some((v, None)) = parse_number_and_inline_unit(tokens[1])
    {
        (v, (cat, idx), &tokens[2..])
    } else if tokens.len() >= 3
        && let Some((v, None)) = parse_number_and_inline_unit(tokens[0])
    {
        (v, parse_unit(tokens[1])?, &tokens[2..])
    } else {
        return None;
    };

    let target_token = match rest {
        [conn, target] if is_connector(conn) => *target,
        [target] => *target,
        _ => return None,
    };
    let (to_cat, to_idx) = parse_unit(target_token)?;
    if from_cat != to_cat || from_idx == to_idx {
        return None;
    }
    let converted = convert_by_index(from_cat, from_idx, to_idx, value, None)?;
    let from_spec = from_cat.units()[from_idx];
    let to_spec = to_cat.units()[to_idx];
    let is_approximate = to_cat == UnitCategory::Currency;
    let src_fmt = format_with_unit(value, from_cat, from_spec);
    let dst_fmt = format_with_unit(converted, to_cat, to_spec);
    Some(ConversionResult {
        formatted_value: dst_fmt.clone(),
        copy_value: dst_fmt.clone(),
        expression: format!("{src_fmt} → {dst_fmt}"),
        is_approximate,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposes_all_15_macos_categories_and_at_least_50_currencies() {
        assert_eq!(UnitCategory::ALL.len(), 15);
        for (i, cat) in UnitCategory::ALL.iter().enumerate() {
            assert_eq!(cat.index() as usize, i);
            assert_eq!(UnitCategory::from_index(i as u8), *cat);
            assert!(cat.units().len() >= 3);
            let (a, b) = cat.default_pair();
            assert!(a < cat.units().len() && b < cat.units().len() && a != b);
        }
        assert!(UnitCategory::Currency.units().len() >= 50);
    }

    #[test]
    fn converts_temperature_length_mass_storage_speed_and_time() {
        let temp = evaluate_conversion("30 c to f").expect("30 C -> 86 F");
        assert_eq!(temp.formatted_value, "86 °F");
        assert!(!temp.is_approximate);

        let temp_back = evaluate_conversion("86°F em celsius").expect("86 F -> 30 C");
        assert_eq!(temp_back.formatted_value, "30 °C");

        let dist = evaluate_conversion("5 km to mi").expect("5 km -> mi");
        assert!(dist.formatted_value.starts_with("3.1069 mi"));

        let mass = evaluate_conversion("70 kg para lb").expect("70 kg -> lb");
        assert!(mass.formatted_value.starts_with("154.3236 lb"));

        let data = evaluate_conversion("1.5 gb to mb").expect("1.5 GB -> 1536 MB");
        assert_eq!(data.formatted_value, "1536 MB");

        let speed = evaluate_conversion("100 km/h to mph").expect("100 km/h -> mph");
        assert!(speed.formatted_value.starts_with("62.1371 mph"));

        let time = evaluate_conversion("2,5 h to min").expect("2.5 h -> 150 min");
        assert_eq!(time.formatted_value, "150 min");
    }

    #[test]
    fn converts_new_categories_including_inverse_fuel_and_currency_overrides() {
        // Fuel inverse: 10 km/L == 10 L/100km; 20 km/L == 5 L/100km; <= 0 returns None.
        assert!((convert_by_index(UnitCategory::Fuel, 0, 1, 20.0, None).unwrap() - 5.0).abs() < 1e-9);
        assert!((convert_by_index(UnitCategory::Fuel, 1, 0, 5.0, None).unwrap() - 20.0).abs() < 1e-9);
        assert_eq!(convert_by_index(UnitCategory::Fuel, 1, 0, 0.0, None), None);

        // Angle, Area, Energy, Force, Power, Pressure.
        assert!((convert_by_index(UnitCategory::Angle, 0, 1, 180.0, None).unwrap() - core::f64::consts::PI).abs() < 1e-9);
        assert!((convert_by_index(UnitCategory::Area, 3, 2, 1.0, None).unwrap() - 10_000.0).abs() < 1e-6);
        assert!((convert_by_index(UnitCategory::Energy, 5, 1, 1.0, None).unwrap() - 3_600.0).abs() < 1e-6);
        assert!((convert_by_index(UnitCategory::Force, 1, 0, 2.0, None).unwrap() - 2_000.0).abs() < 1e-6);
        assert!((convert_by_index(UnitCategory::Power, 1, 0, 1.5, None).unwrap() - 1_500.0).abs() < 1e-6);
        assert!((convert_by_index(UnitCategory::Pressure, 3, 1, 1.0, None).unwrap() - 100.0).abs() < 1e-6);

        // Live currency override injection (USD -> BRL at 6.00 instead of fallback 5.75).
        let override_fn = |code: &str| match code {
            "USD" => Some(1.0),
            "BRL" => Some(1.0 / 6.0),
            _ => None,
        };
        let v = convert_by_index(UnitCategory::Currency, 0, 1, 100.0, Some(&override_fn)).unwrap();
        assert!((v - 600.0).abs() < 1e-9);
    }

    #[test]
    fn converts_currencies_with_approximate_flag_and_ignores_non_conversions() {
        let usd = evaluate_conversion("100 usd to brl").expect("100 USD -> BRL");
        assert!(usd.is_approximate);
        assert!(usd.formatted_value.starts_with("R$ 575.00"));

        let brl = evaluate_conversion("R$ 575 em usd").expect("R$ 575 -> USD");
        assert!(brl.is_approximate);
        assert_eq!(brl.formatted_value, "$100.00");

        assert_eq!(evaluate_conversion("10 kg to km"), None);
        assert_eq!(evaluate_conversion("10 m to m"), None);
        assert_eq!(evaluate_conversion("chrome"), None);
        assert_eq!(evaluate_conversion("2 + 2"), None);
    }
}
