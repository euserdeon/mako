//! Pure unit and offline reference-rate currency converter for Spotlight search.
//!
//! Zero network calls and zero idle overhead: evaluates natural English and Portuguese queries
//! such as `30 c to f`, `5 km to mi`, `100 usd to brl`, `R$ 250 em usd`, `1.5 gb to mb`,
//! `100 km/h to mph`, or `70 kg para lb`.

/// Evaluated unit or currency conversion ready for Spotlight display and clipboard copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversionResult {
    /// Formatted result with unit symbol (e.g. `"86 °F"`, `"3.11 mi"`, `"R$ 565.00"`).
    pub formatted_value: String,
    /// Clean copyable string (e.g. `"86 °F"` or `"565.00"`).
    pub copy_value: String,
    /// Normalized source expression (e.g. `"30 °C → 86 °F"`).
    pub expression: String,
    /// `true` for offline reference-rate currency conversions (displayed with `≈`).
    pub is_approximate: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    // Temperature
    Celsius,
    Fahrenheit,
    Kelvin,
    // Length (base: meter)
    Millimeter,
    Centimeter,
    Meter,
    Kilometer,
    Inch,
    Foot,
    Yard,
    Mile,
    // Mass (base: kilogram)
    Milligram,
    Gram,
    Kilogram,
    Ounce,
    Pound,
    // Digital storage (base: byte, 1024-step)
    Byte,
    Kilobyte,
    Megabyte,
    Gigabyte,
    Terabyte,
    // Speed (base: m/s)
    MetersPerSec,
    KmPerHour,
    MilesPerHour,
    Knot,
    // Time (base: second)
    Millisecond,
    Second,
    Minute,
    Hour,
    Day,
    Week,
    // Volume (base: liter)
    Milliliter,
    Liter,
    FluidOunce,
    Cup,
    Pint,
    Gallon,
    // Currency (offline reference rates relative to USD)
    Usd,
    Brl,
    Eur,
    Gbp,
    Jpy,
    Cad,
    Aud,
    Chf,
    Ars,
    Mxn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dimension {
    Temperature,
    Length,
    Mass,
    Storage,
    Speed,
    Time,
    Volume,
    Currency,
}

impl Unit {
    const fn dimension(self) -> Dimension {
        match self {
            Self::Celsius | Self::Fahrenheit | Self::Kelvin => Dimension::Temperature,
            Self::Millimeter
            | Self::Centimeter
            | Self::Meter
            | Self::Kilometer
            | Self::Inch
            | Self::Foot
            | Self::Yard
            | Self::Mile => Dimension::Length,
            Self::Milligram | Self::Gram | Self::Kilogram | Self::Ounce | Self::Pound => {
                Dimension::Mass
            }
            Self::Byte | Self::Kilobyte | Self::Megabyte | Self::Gigabyte | Self::Terabyte => {
                Dimension::Storage
            }
            Self::MetersPerSec | Self::KmPerHour | Self::MilesPerHour | Self::Knot => {
                Dimension::Speed
            }
            Self::Millisecond
            | Self::Second
            | Self::Minute
            | Self::Hour
            | Self::Day
            | Self::Week => Dimension::Time,
            Self::Milliliter
            | Self::Liter
            | Self::FluidOunce
            | Self::Cup
            | Self::Pint
            | Self::Gallon => Dimension::Volume,
            Self::Usd
            | Self::Brl
            | Self::Eur
            | Self::Gbp
            | Self::Jpy
            | Self::Cad
            | Self::Aud
            | Self::Chf
            | Self::Ars
            | Self::Mxn => Dimension::Currency,
        }
    }

    const fn symbol(self) -> &'static str {
        match self {
            Self::Celsius => "°C",
            Self::Fahrenheit => "°F",
            Self::Kelvin => "K",
            Self::Millimeter => "mm",
            Self::Centimeter => "cm",
            Self::Meter => "m",
            Self::Kilometer => "km",
            Self::Inch => "in",
            Self::Foot => "ft",
            Self::Yard => "yd",
            Self::Mile => "mi",
            Self::Milligram => "mg",
            Self::Gram => "g",
            Self::Kilogram => "kg",
            Self::Ounce => "oz",
            Self::Pound => "lb",
            Self::Byte => "B",
            Self::Kilobyte => "KB",
            Self::Megabyte => "MB",
            Self::Gigabyte => "GB",
            Self::Terabyte => "TB",
            Self::MetersPerSec => "m/s",
            Self::KmPerHour => "km/h",
            Self::MilesPerHour => "mph",
            Self::Knot => "kn",
            Self::Millisecond => "ms",
            Self::Second => "s",
            Self::Minute => "min",
            Self::Hour => "h",
            Self::Day => "d",
            Self::Week => "wk",
            Self::Milliliter => "mL",
            Self::Liter => "L",
            Self::FluidOunce => "fl oz",
            Self::Cup => "cup",
            Self::Pint => "pt",
            Self::Gallon => "gal",
            Self::Usd => "USD",
            Self::Brl => "BRL",
            Self::Eur => "EUR",
            Self::Gbp => "GBP",
            Self::Jpy => "JPY",
            Self::Cad => "CAD",
            Self::Aud => "AUD",
            Self::Chf => "CHF",
            Self::Ars => "ARS",
            Self::Mxn => "MXN",
        }
    }

    const fn currency_prefix(self) -> Option<&'static str> {
        match self {
            Self::Usd => Some("$"),
            Self::Brl => Some("R$ "),
            Self::Eur => Some("€"),
            Self::Gbp => Some("£"),
            Self::Jpy => Some("¥"),
            _ => None,
        }
    }

    /// Multiplicative factor to this dimension's canonical base unit (non-temperature).
    const fn to_base_factor(self) -> f64 {
        match self {
            // Length -> meters
            Self::Millimeter => 0.001,
            Self::Centimeter => 0.01,
            Self::Meter => 1.0,
            Self::Kilometer => 1000.0,
            Self::Inch => 0.0254,
            Self::Foot => 0.3048,
            Self::Yard => 0.9144,
            Self::Mile => 1609.344,
            // Mass -> kilograms
            Self::Milligram => 1e-6,
            Self::Gram => 0.001,
            Self::Kilogram => 1.0,
            Self::Ounce => 0.028_349_523_125,
            Self::Pound => 0.453_592_37,
            // Storage -> bytes (binary 1024)
            Self::Byte => 1.0,
            Self::Kilobyte => 1024.0,
            Self::Megabyte => 1024.0 * 1024.0,
            Self::Gigabyte => 1024.0 * 1024.0 * 1024.0,
            Self::Terabyte => 1024.0 * 1024.0 * 1024.0 * 1024.0,
            // Speed -> m/s
            Self::MetersPerSec => 1.0,
            Self::KmPerHour => 1.0 / 3.6,
            Self::MilesPerHour => 0.44704,
            Self::Knot => 1852.0 / 3600.0,
            // Time -> seconds
            Self::Millisecond => 0.001,
            Self::Second => 1.0,
            Self::Minute => 60.0,
            Self::Hour => 3600.0,
            Self::Day => 86_400.0,
            Self::Week => 604_800.0,
            // Volume -> liters
            Self::Milliliter => 0.001,
            Self::Liter => 1.0,
            Self::FluidOunce => 0.029_573_529_562_5,
            Self::Cup => 0.236_588_236_5,
            Self::Pint => 0.473_176_473,
            Self::Gallon => 3.785_411_784,
            // Currency -> USD (offline reference rates; displayed with ≈)
            Self::Usd => 1.0,
            Self::Brl => 1.0 / 5.75,
            Self::Eur => 1.08,
            Self::Gbp => 1.27,
            Self::Jpy => 1.0 / 152.0,
            Self::Cad => 1.0 / 1.38,
            Self::Aud => 1.0 / 1.53,
            Self::Chf => 1.13,
            Self::Ars => 1.0 / 1050.0,
            Self::Mxn => 1.0 / 20.0,
            Self::Celsius | Self::Fahrenheit | Self::Kelvin => 1.0,
        }
    }
}

fn parse_unit(token: &str) -> Option<Unit> {
    let norm = token
        .trim()
        .trim_end_matches('.')
        .to_lowercase()
        .replace(['°', 'º'], "");
    match norm.as_str() {
        // Temperature
        "c" | "celsius" | "centigrade" => Some(Unit::Celsius),
        "f" | "fahrenheit" => Some(Unit::Fahrenheit),
        "k" | "kelvin" => Some(Unit::Kelvin),
        // Length
        "mm" | "millimeter" | "millimeters" | "milimetro" | "milimetros" | "milímetro"
        | "milímetros" => Some(Unit::Millimeter),
        "cm" | "centimeter" | "centimeters" | "centimetro" | "centimetros" | "centímetro"
        | "centímetros" => Some(Unit::Centimeter),
        "m" | "meter" | "meters" | "metro" | "metros" => Some(Unit::Meter),
        "km" | "kilometer" | "kilometers" | "quilometro" | "quilometros" | "quilômetro"
        | "quilômetros" => Some(Unit::Kilometer),
        "in" | "inch" | "inches" | "pol" | "polegada" | "polegadas" => Some(Unit::Inch),
        "ft" | "foot" | "feet" | "pe" | "pes" | "pé" | "pés" => Some(Unit::Foot),
        "yd" | "yard" | "yards" | "jarda" | "jardas" => Some(Unit::Yard),
        "mi" | "mile" | "miles" | "milha" | "milhas" => Some(Unit::Mile),
        // Mass
        "mg" | "milligram" | "milligrams" | "miligrama" | "miligramas" => Some(Unit::Milligram),
        "g" | "gram" | "grams" | "grama" | "gramas" => Some(Unit::Gram),
        "kg" | "kilo" | "kilos" | "kilogram" | "kilograms" | "quilo" | "quilos" => {
            Some(Unit::Kilogram)
        }
        "oz" | "ounce" | "ounces" | "onca" | "oncas" | "onça" | "onças" => Some(Unit::Ounce),
        "lb" | "lbs" | "pound" | "pounds" | "libra" | "libras" => Some(Unit::Pound),
        // Storage
        "b" | "byte" | "bytes" => Some(Unit::Byte),
        "kb" | "kib" | "kilobyte" | "kilobytes" => Some(Unit::Kilobyte),
        "mb" | "mib" | "megabyte" | "megabytes" => Some(Unit::Megabyte),
        "gb" | "gib" | "gigabyte" | "gigabytes" => Some(Unit::Gigabyte),
        "tb" | "tib" | "terabyte" | "terabytes" => Some(Unit::Terabyte),
        // Speed
        "m/s" | "mps" => Some(Unit::MetersPerSec),
        "km/h" | "kmh" | "kph" => Some(Unit::KmPerHour),
        "mph" | "mi/h" => Some(Unit::MilesPerHour),
        "kn" | "kt" | "kts" | "knot" | "knots" | "nos" | "nós" => Some(Unit::Knot),
        // Time
        "ms" | "millis" | "millisecond" | "milliseconds" => Some(Unit::Millisecond),
        "s" | "sec" | "secs" | "seg" | "segs" | "second" | "seconds" | "segundo" | "segundos" => {
            Some(Unit::Second)
        }
        "min" | "mins" | "minute" | "minutes" | "minuto" | "minutos" => Some(Unit::Minute),
        "h" | "hr" | "hrs" | "hour" | "hours" | "hora" | "horas" => Some(Unit::Hour),
        "d" | "day" | "days" | "dia" | "dias" => Some(Unit::Day),
        "wk" | "wks" | "week" | "weeks" | "semana" | "semanas" => Some(Unit::Week),
        // Volume
        "ml" | "milliliter" | "milliliters" | "mililitro" | "mililitros" => Some(Unit::Milliliter),
        "l" | "liter" | "liters" | "litre" | "litres" | "litro" | "litros" => Some(Unit::Liter),
        "floz" | "fl_oz" => Some(Unit::FluidOunce),
        "cup" | "cups" | "xicara" | "xicaras" | "xícara" | "xícaras" => Some(Unit::Cup),
        "pt" | "pint" | "pints" => Some(Unit::Pint),
        "gal" | "gallon" | "gallons" | "galao" | "galão" | "galoes" | "galões" => {
            Some(Unit::Gallon)
        }
        // Currencies
        "usd" | "$" | "us$" | "dollar" | "dollars" | "dolar" | "dolares" | "dólar" | "dólares" => {
            Some(Unit::Usd)
        }
        "brl" | "r$" | "real" | "reais" => Some(Unit::Brl),
        "eur" | "€" | "euro" | "euros" => Some(Unit::Eur),
        "gbp" | "£" => Some(Unit::Gbp),
        "jpy" | "¥" | "yen" | "iene" | "ienes" => Some(Unit::Jpy),
        "cad" => Some(Unit::Cad),
        "aud" => Some(Unit::Aud),
        "chf" => Some(Unit::Chf),
        "ars" => Some(Unit::Ars),
        "mxn" => Some(Unit::Mxn),
        _ => None,
    }
}

fn convert_value(val: f64, from: Unit, to: Unit) -> Option<f64> {
    if from.dimension() != to.dimension() || from == to {
        return None;
    }
    if from.dimension() == Dimension::Temperature {
        let celsius = match from {
            Unit::Celsius => val,
            Unit::Fahrenheit => (val - 32.0) * 5.0 / 9.0,
            Unit::Kelvin => val - 273.15,
            _ => return None,
        };
        let out = match to {
            Unit::Celsius => celsius,
            Unit::Fahrenheit => celsius * 9.0 / 5.0 + 32.0,
            Unit::Kelvin => celsius + 273.15,
            _ => return None,
        };
        return out.is_finite().then_some(out);
    }
    let base = val * from.to_base_factor();
    let out = base / to.to_base_factor();
    out.is_finite().then_some(out)
}

fn format_number(val: f64, currency: bool) -> String {
    if currency {
        return format!("{val:.2}");
    }
    let abs = val.abs();
    let raw = if abs == 0.0 {
        "0".to_string()
    } else if abs >= 1000.0 {
        format!("{:.2}", val)
    } else if abs >= 1.0 {
        format!("{:.4}", val)
    } else {
        format!("{:.6}", val)
    };
    if raw.contains('.') {
        raw.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        raw
    }
}

fn format_with_unit(val: f64, unit: Unit) -> String {
    let is_currency = unit.dimension() == Dimension::Currency;
    let num = format_number(val, is_currency);
    if is_currency && let Some(prefix) = unit.currency_prefix() {
        return format!("{prefix}{num}");
    }
    format!("{num} {}", unit.symbol())
}

fn parse_number_and_inline_unit(raw: &str) -> Option<(f64, Option<&str>)> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    // Check leading currency symbols: `$100`, `R$100`, `€50`, `£20`, `¥1000`.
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

    // Split leading numeric characters from trailing inline unit (e.g. `"30c"`, `"5.5km"`).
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

    // Parse leading value + source unit across supported patterns:
    // - `["$100", "to", "brl"]` / `["30c", "to", "f"]`
    // - `["R$", "100", "em", "usd"]`
    // - `["30", "c", "to", "f"]` / `["5", "km", "mi"]`
    let (value, from_unit, rest) = if let Some((v, Some(inline))) =
        parse_number_and_inline_unit(tokens[0])
    {
        (v, parse_unit(inline)?, &tokens[1..])
    } else if tokens.len() >= 3
        && let Some(prefix_unit) = parse_unit(tokens[0])
        && prefix_unit.dimension() == Dimension::Currency
        && let Some((v, None)) = parse_number_and_inline_unit(tokens[1])
    {
        (v, prefix_unit, &tokens[2..])
    } else if tokens.len() >= 3
        && let Some((v, None)) = parse_number_and_inline_unit(tokens[0])
    {
        (v, parse_unit(tokens[1])?, &tokens[2..])
    } else {
        return None;
    };

    // Remaining tokens must be `[connector, target_unit]` or `[target_unit]`.
    let target_token = match rest {
        [conn, target] if is_connector(conn) => *target,
        [target] => *target,
        _ => return None,
    };
    let to_unit = parse_unit(target_token)?;
    let converted = convert_value(value, from_unit, to_unit)?;
    let is_approximate = to_unit.dimension() == Dimension::Currency;
    let src_fmt = format_with_unit(value, from_unit);
    let dst_fmt = format_with_unit(converted, to_unit);
    let copy_value = dst_fmt.clone();
    Some(ConversionResult {
        formatted_value: dst_fmt.clone(),
        copy_value,
        expression: format!("{src_fmt} → {dst_fmt}"),
        is_approximate,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn converts_currencies_with_approximate_flag_and_ignores_non_conversions() {
        let usd = evaluate_conversion("100 usd to brl").expect("100 USD -> BRL");
        assert!(usd.is_approximate);
        assert!(usd.formatted_value.starts_with("R$ 575.00"));

        let brl = evaluate_conversion("R$ 575 em usd").expect("R$ 575 -> USD");
        assert!(brl.is_approximate);
        assert_eq!(brl.formatted_value, "$100.00");

        // Incompatible dimensions or normal app searches return None.
        assert_eq!(evaluate_conversion("10 kg to km"), None);
        assert_eq!(evaluate_conversion("10 m to m"), None);
        assert_eq!(evaluate_conversion("chrome"), None);
        assert_eq!(evaluate_conversion("2 + 2"), None);
    }
}
