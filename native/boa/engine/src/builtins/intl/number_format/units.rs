//! What goes around a formatted number: percent signs, currencies and units.
//!
//! ICU4X only formats the numbers themselves, so the patterns of the most used languages are here.
//! Languages that aren't listed get the pattern that most languages share.

use icu_locale::Locale;

use super::options::{CurrencyDisplay, CurrencySign, UnitDisplay};

/// The space that goes between a number and its unit, where lines don't break.
const SPACE: &str = "\u{a0}";

/// How many digits after the decimal sign a currency has, as in ISO 4217.
pub(super) fn currency_digits(currency: &str) -> u8 {
    match currency {
        "BIF" | "CLP" | "DJF" | "GNF" | "ISK" | "JPY" | "KMF" | "KRW" | "PYG" | "RWF" | "UGX"
        | "UYI" | "VND" | "VUV" | "XAF" | "XOF" | "XPF" => 0,
        "BHD" | "IQD" | "JOD" | "KWD" | "LYD" | "OMR" | "TND" => 3,
        "CLF" | "UYW" => 4,
        _ => 2,
    }
}

/// The short sign of a currency, the same for all countries that use the sign.
fn narrow_sign(currency: &str) -> Option<&'static str> {
    Some(match currency {
        "USD" | "CAD" | "AUD" | "NZD" | "MXN" | "HKD" | "SGD" | "TWD" | "ARS" | "CLP" | "COP" => {
            "$"
        }
        "EUR" => "€",
        "GBP" => "£",
        "JPY" | "CNY" => "¥",
        "KRW" => "₩",
        "INR" => "₹",
        "BRL" => "R$",
        "ILS" => "₪",
        "VND" => "₫",
        "PHP" => "₱",
        "TRY" => "₺",
        "RUB" => "₽",
        "UAH" => "₴",
        "NGN" => "₦",
        "KZT" => "₸",
        "PLN" => "zł",
        "CZK" => "Kč",
        "HUF" => "Ft",
        "SEK" | "NOK" | "DKK" | "ISK" => "kr",
        "THB" => "฿",
        "ZAR" => "R",
        _ => return None,
    })
}

/// The sign of a currency that can't be mistaken for another one in this place.
fn full_sign(currency: &str, language: &str, region: Option<&str>) -> Option<&'static str> {
    let home = match currency {
        "USD" if region == Some("MX") => return None,
        "USD" => language == "en" && matches!(region, None | Some("US")) || region == Some("US"),
        "CAD" => region == Some("CA"),
        "AUD" => region == Some("AU"),
        "NZD" => region == Some("NZ"),
        "MXN" => region == Some("MX"),
        "HKD" => region == Some("HK"),
        "SGD" => region == Some("SG"),
        "TWD" => region == Some("TW") || (language == "zh" && region.is_none()),
        "ARS" => region == Some("AR"),
        "CLP" => region == Some("CL"),
        "COP" => region == Some("CO"),
        "CNY" => language == "zh",
        "SEK" => language == "sv",
        "NOK" => matches!(language, "nb" | "no" | "nn"),
        "DKK" => language == "da",
        "PLN" => language == "pl",
        "CZK" => language == "cs",
        "HUF" => language == "hu",
        "TRY" => language == "tr",
        "RUB" => language == "ru",
        "UAH" => matches!(language, "uk" | "ru"),
        "ZAR" => region == Some("ZA"),
        "THB" => language == "th",
        "ISK" | "NGN" | "KZT" => false,
        "GBP" => !matches!(language, "fr" | "es" | "pl" | "sv"),
        "JPY" => language == "en" && matches!(region, None | Some("US")),
        // Mexico writes the letters of every other currency.
        _ if region == Some("MX") => return None,
        "EUR" if region == Some("CH") => return None,
        _ => true,
    };
    if home {
        return narrow_sign(currency);
    }
    Some(match (currency, language) {
        ("USD", "de" | "ru" | "ja" | "tr") => "$",
        ("USD", "it" | "pl") => return None,
        ("USD", "fr") => "$US",
        ("USD", _) => "US$",
        ("CAD", "fr") => "$CA",
        ("CAD", _) => "CA$",
        ("AUD", "fr") => "$AU",
        ("AUD", "de") => "AU$",
        ("AUD", _) => "A$",
        ("NZD", _) => "NZ$",
        ("MXN", _) => "MX$",
        ("HKD", _) => "HK$",
        ("TWD", _) => "NT$",
        ("CNY", _) => "CN¥",
        ("GBP", "fr") => "£GB",
        ("JPY", "ja") => "\u{ffe5}",
        ("JPY", "de" | "ru" | "tr") => "¥",
        ("JPY", "en" | "zh" | "ko" | "nl" | "pt") => "JP¥",
        _ => return None,
    })
}

/// A currency's name in English, for one and for more than one.
fn currency_name(currency: &str, is_one: bool) -> Option<&'static str> {
    let (one, more) = match currency {
        "USD" => ("US dollar", "US dollars"),
        "EUR" => ("euro", "euros"),
        "GBP" => ("British pound", "British pounds"),
        "JPY" => ("Japanese yen", "Japanese yen"),
        "CNY" => ("Chinese yuan", "Chinese yuan"),
        "CAD" => ("Canadian dollar", "Canadian dollars"),
        "AUD" => ("Australian dollar", "Australian dollars"),
        "CHF" => ("Swiss franc", "Swiss francs"),
        "INR" => ("Indian rupee", "Indian rupees"),
        "MXN" => ("Mexican peso", "Mexican pesos"),
        "BRL" => ("Brazilian real", "Brazilian reals"),
        "KRW" => ("South Korean won", "South Korean won"),
        _ => return None,
    };
    Some(if is_one { one } else { more })
}

/// Where a language puts the sign of a currency.
enum Place {
    /// Before the number, with this in between.
    Before(&'static str),
    /// After the number, with a space in between.
    After,
}

fn currency_place(language: &str, region: Option<&str>) -> Place {
    match (language, region) {
        ("de", Some("AT" | "CH" | "LI")) | ("nl" | "nb" | "no", _) => Place::Before(SPACE),
        ("pt", Some("PT")) => Place::After,
        ("pt", _) => Place::Before(SPACE),
        ("es", Some("MX" | "US" | "AR" | "CL" | "CO" | "PE")) => Place::Before(""),
        (
            "en" | "zh" | "ja" | "ko" | "th" | "hi" | "tr" | "fil" | "bn" | "ta" | "te" | "mr"
            | "ms" | "id",
            _,
        ) => Place::Before(""),
        _ => Place::After,
    }
}

/// Puts something before a number, but after its sign.
fn put_before(number: &str, sign: &str, space: &str) -> String {
    let digits = number.find(|c: char| !matches!(c, '-' | '+' | '\u{2212}' | '\u{200e}' | '\u{200f}'));
    let (minus, digits) = number.split_at(digits.unwrap_or(0));
    // Letters never touch the number: "CHF 5", but "$5".
    let space = if space.is_empty() && sign.ends_with(char::is_alphabetic) { SPACE } else { space };
    format!("{minus}{sign}{space}{digits}")
}

fn place(locale: &Locale) -> (&str, Option<&str>) {
    (locale.id.language.as_str(), locale.id.region.as_ref().map(|region| region.as_str()))
}

/// Writes a number that is already multiplied by 100 as a percentage.
pub(super) fn percent(locale: &Locale, number: &str) -> String {
    match place(locale).0 {
        "tr" | "eu" => put_before(number, "%", ""),
        "de" if place(locale).1 == Some("CH") => format!("{number}%"),
        "es" if place(locale).1 == Some("MX") => format!("{number}%"),
        "fr" | "de" | "es" | "ru" | "uk" | "sv" | "nb" | "no" | "nn" | "da" | "fi" | "cs" | "sk" | "bg"
        | "ro" | "hr" | "sl" | "lt" | "be" => format!("{number}{SPACE}%"),
        "ar" | "fa" if !number.contains(|c: char| c.is_ascii_digit()) => format!("{number}٪"),
        _ => format!("{number}%"),
    }
}

/// Writes an amount of money.
pub(super) fn money(
    locale: &Locale,
    number: &str,
    currency: &str,
    display: CurrencyDisplay,
    sign: CurrencySign,
) -> String {
    let (language, region) = place(locale);
    let symbol = match display {
        CurrencyDisplay::Code => None,
        CurrencyDisplay::Symbol => full_sign(currency, language, region),
        CurrencyDisplay::NarrowSymbol => narrow_sign(currency),
        CurrencyDisplay::Name => {
            let name = currency_name(currency, number == "1" || number == "1.00");
            let name = name.filter(|_| language == "en").unwrap_or(currency);
            return format!("{number} {name}");
        }
    };
    let is_negative = number.starts_with(['-', '\u{2212}']);
    let is_accounting = matches!(sign, CurrencySign::Accounting) && is_negative;
    let brackets = is_accounting && matches!(language, "en" | "zh" | "ja" | "ko" | "fr" | "it");
    let number = if brackets { number.trim_start_matches(['-', '\u{2212}']) } else { number };
    let symbol = symbol.unwrap_or(currency);
    // The Dutch and the Swiss put the minus right before the digits.
    let money = match currency_place(language, region) {
        Place::Before(space) if is_negative && matches!((language, region), ("nl", _)) => {
            format!("{symbol}{space}{number}")
        }
        Place::Before(_) if is_negative && region == Some("CH") => format!("{symbol}{number}"),
        Place::Before(space) => put_before(number, symbol, space),
        Place::After => format!("{number}{SPACE}{symbol}"),
    };
    if brackets { format!("({money})") } else { money }
}

/// One unit: its long name for one and for more, its short one and its narrow one.
fn unit_names(unit: &str) -> Option<[&'static str; 4]> {
    Some(match unit {
        "acre" => ["acre", "acres", " ac", "ac"],
        "bit" => ["bit", "bits", " bit", "bit"],
        "byte" => ["byte", "bytes", " byte", "B"],
        "celsius" => ["degree Celsius", "degrees Celsius", "°C", "°C"],
        "centimeter" => ["centimeter", "centimeters", " cm", "cm"],
        "day" => ["day", "days", " day", "d"],
        "degree" => ["degree", "degrees", " deg", "°"],
        "fahrenheit" => ["degree Fahrenheit", "degrees Fahrenheit", "°F", "°"],
        "fluid-ounce" => ["fluid ounce", "fluid ounces", " fl oz", "fl oz"],
        "foot" => ["foot", "feet", " ft", "′"],
        "gallon" => ["gallon", "gallons", " gal", "gal"],
        "gigabit" => ["gigabit", "gigabits", " Gb", "Gb"],
        "gigabyte" => ["gigabyte", "gigabytes", " GB", "GB"],
        "gram" => ["gram", "grams", " g", "g"],
        "hectare" => ["hectare", "hectares", " ha", "ha"],
        "hour" => ["hour", "hours", " hr", "h"],
        "inch" => ["inch", "inches", " in", "″"],
        "kilobit" => ["kilobit", "kilobits", " kb", "kb"],
        "kilobyte" => ["kilobyte", "kilobytes", " kB", "kB"],
        "kilogram" => ["kilogram", "kilograms", " kg", "kg"],
        "kilometer" => ["kilometer", "kilometers", " km", "km"],
        "liter" => ["liter", "liters", " L", "L"],
        "megabit" => ["megabit", "megabits", " Mb", "Mb"],
        "megabyte" => ["megabyte", "megabytes", " MB", "MB"],
        "meter" => ["meter", "meters", " m", "m"],
        "microsecond" => ["microsecond", "microseconds", " μs", "μs"],
        "mile" => ["mile", "miles", " mi", "mi"],
        "mile-scandinavian" => ["mile-scandinavian", "miles-scandinavian", " smi", "smi"],
        "milliliter" => ["milliliter", "milliliters", " mL", "mL"],
        "millimeter" => ["millimeter", "millimeters", " mm", "mm"],
        "millisecond" => ["millisecond", "milliseconds", " ms", "ms"],
        "minute" => ["minute", "minutes", " min", "m"],
        "month" => ["month", "months", " mth", "m"],
        "nanosecond" => ["nanosecond", "nanoseconds", " ns", "ns"],
        "ounce" => ["ounce", "ounces", " oz", "oz"],
        "percent" => ["percent", "percent", "%", "%"],
        "petabyte" => ["petabyte", "petabytes", " PB", "PB"],
        "pound" => ["pound", "pounds", " lb", "#"],
        "second" => ["second", "seconds", " sec", "s"],
        "stone" => ["stone", "stones", " st", "st"],
        "terabit" => ["terabit", "terabits", " Tb", "Tb"],
        "terabyte" => ["terabyte", "terabytes", " TB", "TB"],
        "week" => ["week", "weeks", " wk", "w"],
        "yard" => ["yard", "yards", " yd", "yd"],
        "year" => ["year", "years", " yr", "y"],
        _ => return None,
    })
}

/// Writes a number with its unit. The names are the English ones.
pub(super) fn measure(number: &str, unit: &str, display: UnitDisplay) -> String {
    let is_one = number == "1";
    let (first, second) = match unit.split_once("-per-") {
        Some((first, second)) => (first, unit_names(second)),
        None => (unit, None),
    };
    let Some([one, more, short, narrow]) = unit_names(first) else {
        return format!("{number} {unit}");
    };
    let known = match (display, unit) {
        (UnitDisplay::Short, "mile-per-hour") => Some(" mph"),
        (UnitDisplay::Narrow, "mile-per-hour") => Some("mph"),
        (UnitDisplay::Short, "mile-per-gallon") => Some(" mpg"),
        (UnitDisplay::Narrow, "mile-per-gallon") => Some("mpg"),
        _ => None,
    };
    if let Some(known) = known {
        return format!("{number}{known}");
    }
    // These have a plural in their short form.
    let plural = match unit {
        "day" | "week" | "month" | "year" if !is_one => "s",
        _ => "",
    };
    match (display, second) {
        (UnitDisplay::Long, second) => {
            let name = if is_one { one } else { more };
            let per = second.map(|names| format!(" per {}", names[0])).unwrap_or_default();
            format!("{number} {name}{per}")
        }
        (UnitDisplay::Short, None) => format!("{number}{short}{plural}"),
        (UnitDisplay::Narrow, None) => format!("{number}{narrow}"),
        (UnitDisplay::Short, Some(second)) => format!("{number}{short}/{}", second[3]),
        (UnitDisplay::Narrow, Some(second)) => format!("{number}{narrow}/{}", second[3]),
    }
}
