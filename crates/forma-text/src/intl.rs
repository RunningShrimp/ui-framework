//! Compact pure-Rust CLDR/ICU number, percent, civil date, and plural formatting (`SPEC-V5-06-R4`).
//!
//! Lives in L1 `forma-text` with zero new external dependencies (`ADR-018`) and complements
//! L2 `forma-design::i18n` (message catalogs). Static tables stay tiny (`< 4 KiB`) and unused
//! symbols dead-code-eliminate cleanly on `wasm32`.

use forma_kernel::FormaError;

/// Parsed BCP 47 primary formatting locale (`SPEC-V5-06-R4`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FormatLocale {
    tag: String,
    primary: String,
}

impl FormatLocale {
    /// Parse a BCP 47 / POSIX locale tag, normalizing `_` to `-` and stripping `.encoding`/`@mod`.
    /// Empty or invalid tags fall back to `"en-US"`.
    #[must_use]
    pub fn parse(tag: &str) -> Self {
        let trimmed = tag.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\0');
        let base_end = trimmed.find(['.', '@']).unwrap_or(trimmed.len());
        let base = trimmed.get(..base_end).unwrap_or("").trim();
        if base.is_empty()
            || base.eq_ignore_ascii_case("C")
            || base.eq_ignore_ascii_case("POSIX")
            || !base.is_ascii()
        {
            return Self::fallback();
        }
        let replaced = base.replace('_', "-");
        if replaced.starts_with('-') || replaced.ends_with('-') || replaced.contains("--") {
            return Self::fallback();
        }
        let mut canonical = String::with_capacity(replaced.len());
        let mut primary = String::new();
        for (idx, subtag) in replaced.split('-').enumerate() {
            if subtag.is_empty()
                || subtag.len() > 8
                || !subtag.bytes().all(|b| b.is_ascii_alphanumeric())
            {
                return Self::fallback();
            }
            if idx == 0 {
                if !(2..=3).contains(&subtag.len())
                    || !subtag.bytes().all(|b| b.is_ascii_alphabetic())
                {
                    return Self::fallback();
                }
                for b in subtag.bytes() {
                    let ch = b.to_ascii_lowercase() as char;
                    primary.push(ch);
                    canonical.push(ch);
                }
            } else {
                canonical.push('-');
                if subtag.len() == 4 && subtag.bytes().all(|b| b.is_ascii_alphabetic()) {
                    for (i, b) in subtag.bytes().enumerate() {
                        canonical.push(if i == 0 {
                            b.to_ascii_uppercase() as char
                        } else {
                            b.to_ascii_lowercase() as char
                        });
                    }
                } else if subtag.len() == 2 && subtag.bytes().all(|b| b.is_ascii_alphabetic()) {
                    for b in subtag.bytes() {
                        canonical.push(b.to_ascii_uppercase() as char);
                    }
                } else {
                    for b in subtag.bytes() {
                        canonical.push(b.to_ascii_lowercase() as char);
                    }
                }
            }
        }
        Self {
            tag: canonical,
            primary,
        }
    }

    fn fallback() -> Self {
        Self {
            tag: String::from("en-US"),
            primary: String::from("en"),
        }
    }

    /// Canonicalized BCP 47 tag string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.tag
    }

    /// Lowercase primary language subtag (e.g. `"en"`, `"zh"`, `"ar"`, `"ru"`, `"pl"`).
    #[must_use]
    pub fn primary(&self) -> &str {
        &self.primary
    }
}

/// CLDR cardinal plural category.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Ord, PartialOrd, Hash)]
pub enum CldrPluralCategory {
    /// CLDR `zero`.
    Zero,
    /// CLDR `one`.
    One,
    /// CLDR `two`.
    Two,
    /// CLDR `few`.
    Few,
    /// CLDR `many`.
    Many,
    /// CLDR `other`.
    Other,
}

/// Gregorian civil date (`year` in `1..=9999`, `month` in `1..=12`, `day` in `1..=31`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CivilDate {
    /// Proleptic Gregorian year (`1..=9999`).
    pub year: i32,
    /// Month (`1..=12`).
    pub month: u8,
    /// Day of month (`1..=31`, leap-year validated).
    pub day: u8,
}

/// Date formatting verbosity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DateStyle {
    /// Numeric compact date (e.g. `2/29/2024`, `29.02.2024`).
    Short,
    /// Abbreviated month style (default).
    #[default]
    Medium,
    /// Full localized month name style.
    Long,
}

/// Formatting options for [`format_number`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NumberFormatOptions {
    /// Insert locale-appropriate thousands grouping separators.
    pub use_grouping: bool,
    /// Minimum fraction digits rendered (clamped to `<= max_fraction_digits`).
    pub min_fraction_digits: u8,
    /// Maximum fraction digits rendered (clamped to `<= 9`).
    pub max_fraction_digits: u8,
}

impl Default for NumberFormatOptions {
    fn default() -> Self {
        Self {
            use_grouping: true,
            min_fraction_digits: 0,
            max_fraction_digits: 3,
        }
    }
}

const MAX_FORMAT_MAGNITUDE: f64 = 1e15;

fn locale_separators(primary: &str) -> (&'static str, &'static str, &'static str) {
    match primary {
        "de" | "es" | "pt" | "nl" | "it" => (".", ",", "%"),
        "fr" | "ru" | "pl" => ("\u{00A0}", ",", "\u{00A0}%"),
        _ => (",", ".", "%"),
    }
}

fn is_leap_year(year: i32) -> bool {
    let y = i64::from(year);
    (y.rem_euclid(4) == 0 && y.rem_euclid(100) != 0) || y.rem_euclid(400) == 0
}

fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

fn round_decimal_half_away(abs_val: f64, max_frac: usize) -> (String, String) {
    // Format using Rust's shortest round-trip decimal representation so values like `1.005`
    // round half-away-from-zero in base 10 instead of drifting on binary `10^n` scaling.
    let raw = format!("{abs_val}");
    let (int_raw, frac_raw) = raw.split_once('.').unwrap_or((&raw, ""));
    let mut digits: Vec<u8> = Vec::with_capacity(int_raw.len() + max_frac + 1);
    digits.extend_from_slice(int_raw.as_bytes());
    let int_len = digits.len();
    for i in 0..max_frac {
        digits.push(frac_raw.as_bytes().get(i).copied().unwrap_or(b'0'));
    }
    let round_up = frac_raw
        .as_bytes()
        .get(max_frac)
        .is_some_and(|&d| d >= b'5');
    let mut int_part = String::with_capacity(int_len + 1);
    if round_up {
        let mut carry = true;
        for b in digits.iter_mut().rev() {
            if !carry {
                break;
            }
            if *b == b'9' {
                *b = b'0';
            } else {
                *b += 1;
                carry = false;
            }
        }
        if carry {
            int_part.push('1');
        }
    }
    for &b in digits.get(..int_len).unwrap_or(&[]) {
        int_part.push(b as char);
    }
    let mut frac_part = String::with_capacity(max_frac);
    for &b in digits.get(int_len..).unwrap_or(&[]) {
        frac_part.push(b as char);
    }
    (int_part, frac_part)
}

fn push_grouped(out: &mut String, digits: &str, group_sep: &str) {
    let bytes = digits.as_bytes();
    let len = bytes.len();
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push_str(group_sep);
        }
        out.push(b as char);
    }
}

/// Select the CLDR cardinal plural category for integer `count`.
#[must_use]
pub fn cldr_plural_category(locale: &FormatLocale, count: u64) -> CldrPluralCategory {
    match locale.primary() {
        "ar" => match count {
            0 => CldrPluralCategory::Zero,
            1 => CldrPluralCategory::One,
            2 => CldrPluralCategory::Two,
            _ => match count % 100 {
                3..=10 => CldrPluralCategory::Few,
                11..=99 => CldrPluralCategory::Many,
                _ => CldrPluralCategory::Other,
            },
        },
        // Matches `forma-design::i18n::plural_category_for`.
        "he" | "iw" => match count {
            1 => CldrPluralCategory::One,
            2 => CldrPluralCategory::Two,
            n if n > 10 && n % 10 == 0 => CldrPluralCategory::Many,
            _ => CldrPluralCategory::Other,
        },
        "ru" | "uk" => {
            let m10 = count % 10;
            let m100 = count % 100;
            if m10 == 1 && m100 != 11 {
                CldrPluralCategory::One
            } else if (2..=4).contains(&m10) && !(12..=14).contains(&m100) {
                CldrPluralCategory::Few
            } else {
                CldrPluralCategory::Many
            }
        }
        "pl" => {
            if count == 1 {
                CldrPluralCategory::One
            } else {
                let m10 = count % 10;
                let m100 = count % 100;
                if (2..=4).contains(&m10) && !(12..=14).contains(&m100) {
                    CldrPluralCategory::Few
                } else {
                    CldrPluralCategory::Many
                }
            }
        }
        "fr" => {
            if count <= 1 {
                CldrPluralCategory::One
            } else {
                CldrPluralCategory::Other
            }
        }
        "zh" | "ja" | "ko" => CldrPluralCategory::Other,
        _ => {
            if count == 1 {
                CldrPluralCategory::One
            } else {
                CldrPluralCategory::Other
            }
        }
    }
}

/// Format a finite number using compact locale decimal/grouping separators (ASCII digits for
/// cross-platform determinism).
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] for `NaN`, infinite, or out-of-range magnitudes
/// (`|value| > 1e15` where integer rounding could overflow fixed-point scaling).
pub fn format_number(
    locale: &FormatLocale,
    value: f64,
    opts: NumberFormatOptions,
) -> Result<String, FormaError> {
    if !value.is_finite() || value.abs() > MAX_FORMAT_MAGNITUDE {
        return Err(FormaError::InvalidOperation {
            reason: "format_number requires a finite value with |value| <= 1e15".to_owned(),
        });
    }
    let max_frac = usize::from(opts.max_fraction_digits.min(9));
    let min_frac = usize::from(opts.min_fraction_digits).min(max_frac);
    let (int_part, mut frac_part) = round_decimal_half_away(value.abs(), max_frac);
    while frac_part.len() > min_frac && frac_part.ends_with('0') {
        frac_part.pop();
    }
    let is_zero = int_part.bytes().all(|b| b == b'0') && frac_part.bytes().all(|b| b == b'0');
    let (group_sep, dec_sep, _) = locale_separators(locale.primary());
    let mut out = String::with_capacity(int_part.len() + frac_part.len() + 8);
    if value.is_sign_negative() && !is_zero {
        out.push('-');
    }
    if opts.use_grouping {
        push_grouped(&mut out, &int_part, group_sep);
    } else {
        out.push_str(&int_part);
    }
    if !frac_part.is_empty() {
        out.push_str(dec_sep);
        out.push_str(&frac_part);
    }
    Ok(out)
}

/// Format a ratio (`0.425` -> `"42.5%"` for `en-US`, `"42,5\u{00A0}%"` for `fr-FR`).
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if `ratio` or `ratio * 100.0` is non-finite or
/// exceeds [`format_number`] magnitude bounds.
pub fn format_percent(
    locale: &FormatLocale,
    ratio: f64,
    max_fraction_digits: u8,
) -> Result<String, FormaError> {
    if !ratio.is_finite() {
        return Err(FormaError::InvalidOperation {
            reason: "format_percent requires a finite ratio".to_owned(),
        });
    }
    let scaled = ratio * 100.0;
    let mut formatted = format_number(
        locale,
        scaled,
        NumberFormatOptions {
            use_grouping: true,
            min_fraction_digits: 0,
            max_fraction_digits,
        },
    )?;
    let (_, _, pct_suffix) = locale_separators(locale.primary());
    formatted.push_str(pct_suffix);
    Ok(formatted)
}

const EN_MONTHS_LONG: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const EN_MONTHS_SHORT: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const DE_MONTHS_LONG: [&str; 12] = [
    "Januar",
    "Februar",
    "März",
    "April",
    "Mai",
    "Juni",
    "Juli",
    "August",
    "September",
    "Oktober",
    "November",
    "Dezember",
];
const FR_MONTHS_LONG: [&str; 12] = [
    "janvier",
    "février",
    "mars",
    "avril",
    "mai",
    "juin",
    "juillet",
    "août",
    "septembre",
    "octobre",
    "novembre",
    "décembre",
];
const AR_MONTHS_LONG: [&str; 12] = [
    "يناير",
    "فبراير",
    "مارس",
    "أبريل",
    "مايو",
    "يونيو",
    "يوليو",
    "أغسطس",
    "سبتمبر",
    "أكتوبر",
    "نوفمبر",
    "ديسمبر",
];

/// Format a validated Gregorian [`CivilDate`] according to `locale` and `style`.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] when `year` is outside `1..=9999`, `month` is outside
/// `1..=12`, or `day` exceeds the Gregorian leap-year-aware month length.
pub fn format_date(
    locale: &FormatLocale,
    date: CivilDate,
    style: DateStyle,
) -> Result<String, FormaError> {
    if !(1..=9999).contains(&date.year) {
        return Err(FormaError::InvalidOperation {
            reason: format!("civil date year {} outside 1..=9999", date.year),
        });
    }
    let max_day = days_in_month(date.year, date.month);
    if max_day == 0 || date.day == 0 || date.day > max_day {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "invalid Gregorian date {:04}-{:02}-{:02}",
                date.year, date.month, date.day
            ),
        });
    }
    let mi = usize::from(date.month - 1);
    let out = match (locale.primary(), style) {
        ("en", DateStyle::Short) => format!("{}/{}/{}", date.month, date.day, date.year),
        ("en", DateStyle::Medium) => {
            format!("{} {}, {}", EN_MONTHS_SHORT[mi], date.day, date.year)
        }
        ("en", DateStyle::Long) => {
            format!("{} {}, {}", EN_MONTHS_LONG[mi], date.day, date.year)
        }
        ("de" | "ru" | "pl", DateStyle::Short) => {
            format!("{:02}.{:02}.{:04}", date.day, date.month, date.year)
        }
        ("de", DateStyle::Medium | DateStyle::Long) => {
            format!("{}. {} {}", date.day, DE_MONTHS_LONG[mi], date.year)
        }
        ("fr", DateStyle::Short) => {
            format!("{:02}/{:02}/{:04}", date.day, date.month, date.year)
        }
        ("fr", DateStyle::Medium | DateStyle::Long) => {
            format!("{} {} {}", date.day, FR_MONTHS_LONG[mi], date.year)
        }
        ("zh" | "ja", DateStyle::Short) => format!("{}/{}/{}", date.year, date.month, date.day),
        ("zh" | "ja", DateStyle::Medium | DateStyle::Long) => {
            format!("{}年{}月{}日", date.year, date.month, date.day)
        }
        ("ko", DateStyle::Short) => format!("{}/{}/{}", date.year, date.month, date.day),
        ("ko", DateStyle::Medium | DateStyle::Long) => {
            format!("{}년 {}월 {}일", date.year, date.month, date.day)
        }
        ("ar", DateStyle::Short) => format!("{}/{}/{}", date.year, date.month, date.day),
        ("ar", DateStyle::Medium | DateStyle::Long) => {
            format!("{} {} {}", date.day, AR_MONTHS_LONG[mi], date.year)
        }
        (_, DateStyle::Short) => format!("{:04}-{:02}-{:02}", date.year, date.month, date.day),
        (_, DateStyle::Medium) => {
            format!("{} {}, {}", EN_MONTHS_SHORT[mi], date.day, date.year)
        }
        (_, DateStyle::Long) => {
            format!("{} {}, {}", EN_MONTHS_LONG[mi], date.day, date.year)
        }
    };
    Ok(out)
}

/// Select the localized plural template matching `count` and replace `{count}` with the grouped
/// locale-formatted integer.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if neither the exact category nor `Other` is provided.
pub fn format_plural_message(
    locale: &FormatLocale,
    count: u64,
    forms: &[(CldrPluralCategory, &str)],
) -> Result<String, FormaError> {
    let cat = cldr_plural_category(locale, count);
    let template = forms
        .iter()
        .find(|(c, _)| *c == cat)
        .or_else(|| forms.iter().find(|(c, _)| *c == CldrPluralCategory::Other))
        .map(|(_, t)| *t)
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: "plural forms missing both target category and Other fallback".to_owned(),
        })?;
    let (group_sep, _, _) = locale_separators(locale.primary());
    let mut num = String::new();
    push_grouped(&mut num, &count.to_string(), group_sep);
    Ok(template.replace("{count}", &num))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn intl_formats_numbers_percents_dates_and_extended_cldr_plurals() {
        let en = FormatLocale::parse("en_US.UTF-8");
        let de = FormatLocale::parse("de-DE");
        let fr = FormatLocale::parse("fr-FR");
        let zh = FormatLocale::parse("zh-CN");
        let ar = FormatLocale::parse("ar-SA");
        let he = FormatLocale::parse("he-IL");
        let ru = FormatLocale::parse("ru-RU");
        let pl = FormatLocale::parse("pl-PL");

        assert_eq!(en.as_str(), "en-US");
        assert_eq!(FormatLocale::parse("C").as_str(), "en-US");
        assert_eq!(FormatLocale::parse("").as_str(), "en-US");

        let opts = NumberFormatOptions {
            use_grouping: true,
            min_fraction_digits: 2,
            max_fraction_digits: 2,
        };
        assert_eq!(
            format_number(&en, 1234567.891, opts).unwrap(),
            "1,234,567.89"
        );
        assert_eq!(
            format_number(&de, 1234567.891, opts).unwrap(),
            "1.234.567,89"
        );
        assert_eq!(
            format_number(&fr, 1234567.891, opts).unwrap(),
            "1\u{00A0}234\u{00A0}567,89"
        );
        assert_eq!(format_number(&zh, -0.0, opts).unwrap(), "0.00");
        assert_eq!(format_number(&ar, -42.5, opts).unwrap(), "-42.50");
        assert!(format_number(&en, f64::NAN, opts).is_err());
        assert!(format_number(&en, f64::INFINITY, opts).is_err());
        assert!(format_number(&en, 1e308, opts).is_err());
        assert!(format_number(&en, -1e16, opts).is_err());
        assert_eq!(
            format_number(
                &en,
                1.005,
                NumberFormatOptions {
                    use_grouping: false,
                    min_fraction_digits: 2,
                    max_fraction_digits: 2,
                }
            )
            .unwrap(),
            "1.01"
        );

        assert_eq!(format_percent(&en, 0.425, 1).unwrap(), "42.5%");
        assert_eq!(format_percent(&fr, 0.425, 1).unwrap(), "42,5\u{00A0}%");
        assert!(format_percent(&en, f64::MAX, 1).is_err());

        // Leap years and year-range bounds.
        let leap = CivilDate {
            year: 2024,
            month: 2,
            day: 29,
        };
        assert_eq!(
            format_date(&en, leap, DateStyle::Short).unwrap(),
            "2/29/2024"
        );
        assert_eq!(
            format_date(&de, leap, DateStyle::Short).unwrap(),
            "29.02.2024"
        );
        assert_eq!(
            format_date(&fr, leap, DateStyle::Short).unwrap(),
            "29/02/2024"
        );
        assert_eq!(
            format_date(&zh, leap, DateStyle::Short).unwrap(),
            "2024/2/29"
        );
        assert_eq!(
            format_date(&zh, leap, DateStyle::Long).unwrap(),
            "2024年2月29日"
        );
        assert!(
            format_date(&en, leap, DateStyle::Long)
                .unwrap()
                .contains("February")
        );
        assert!(
            format_date(&ar, leap, DateStyle::Long)
                .unwrap()
                .contains("فبراير")
        );
        assert!(
            format_date(
                &en,
                CivilDate {
                    year: 2025,
                    month: 2,
                    day: 29
                },
                DateStyle::Short
            )
            .is_err()
        );
        assert!(
            format_date(
                &en,
                CivilDate {
                    year: 1900,
                    month: 2,
                    day: 29
                },
                DateStyle::Short
            )
            .is_err()
        );
        assert!(
            format_date(
                &en,
                CivilDate {
                    year: 2000,
                    month: 2,
                    day: 29
                },
                DateStyle::Short
            )
            .is_ok()
        );
        assert!(
            format_date(
                &en,
                CivilDate {
                    year: 0,
                    month: 1,
                    day: 1
                },
                DateStyle::Short
            )
            .is_err()
        );
        assert!(
            format_date(
                &en,
                CivilDate {
                    year: 10000,
                    month: 1,
                    day: 1
                },
                DateStyle::Short
            )
            .is_err()
        );

        // Arabic plurals.
        assert_eq!(cldr_plural_category(&ar, 0), CldrPluralCategory::Zero);
        assert_eq!(cldr_plural_category(&ar, 1), CldrPluralCategory::One);
        assert_eq!(cldr_plural_category(&ar, 2), CldrPluralCategory::Two);
        assert_eq!(cldr_plural_category(&ar, 3), CldrPluralCategory::Few);
        assert_eq!(cldr_plural_category(&ar, 10), CldrPluralCategory::Few);
        assert_eq!(cldr_plural_category(&ar, 11), CldrPluralCategory::Many);
        assert_eq!(cldr_plural_category(&ar, 99), CldrPluralCategory::Many);
        assert_eq!(cldr_plural_category(&ar, 100), CldrPluralCategory::Other);
        assert_eq!(cldr_plural_category(&ar, 103), CldrPluralCategory::Few);
        assert_eq!(cldr_plural_category(&ar, 111), CldrPluralCategory::Many);

        // Hebrew plurals (matches `forma-design::i18n::plural_category_for`:
        // 1=One, 2=Two, n > 10 && n % 10 == 0 = Many, else Other).
        assert_eq!(cldr_plural_category(&he, 0), CldrPluralCategory::Other);
        assert_eq!(cldr_plural_category(&he, 1), CldrPluralCategory::One);
        assert_eq!(cldr_plural_category(&he, 2), CldrPluralCategory::Two);
        assert_eq!(cldr_plural_category(&he, 10), CldrPluralCategory::Other);
        assert_eq!(cldr_plural_category(&he, 20), CldrPluralCategory::Many);
        assert_eq!(cldr_plural_category(&he, 21), CldrPluralCategory::Other);

        // Russian plurals (1 excl 11 = One; 2-4 excl 12-14 = Few; 0,5-9,11-14 = Many).
        assert_eq!(cldr_plural_category(&ru, 1), CldrPluralCategory::One);
        assert_eq!(cldr_plural_category(&ru, 2), CldrPluralCategory::Few);
        assert_eq!(cldr_plural_category(&ru, 5), CldrPluralCategory::Many);
        assert_eq!(cldr_plural_category(&ru, 11), CldrPluralCategory::Many);
        assert_eq!(cldr_plural_category(&ru, 12), CldrPluralCategory::Many);
        assert_eq!(cldr_plural_category(&ru, 14), CldrPluralCategory::Many);
        assert_eq!(cldr_plural_category(&ru, 21), CldrPluralCategory::One);
        assert_eq!(cldr_plural_category(&ru, 22), CldrPluralCategory::Few);
        assert_eq!(cldr_plural_category(&ru, 25), CldrPluralCategory::Many);

        // Polish plurals (1 = One ONLY; 2-4 mod 10 excl 12-14 = Few; all other integers incl 0, 21 = Many).
        assert_eq!(cldr_plural_category(&pl, 0), CldrPluralCategory::Many);
        assert_eq!(cldr_plural_category(&pl, 1), CldrPluralCategory::One);
        assert_eq!(cldr_plural_category(&pl, 2), CldrPluralCategory::Few);
        assert_eq!(cldr_plural_category(&pl, 5), CldrPluralCategory::Many);
        assert_eq!(cldr_plural_category(&pl, 12), CldrPluralCategory::Many);
        assert_eq!(cldr_plural_category(&pl, 21), CldrPluralCategory::Many);
        assert_eq!(cldr_plural_category(&pl, 22), CldrPluralCategory::Few);

        // French / CJK / English plurals.
        assert_eq!(cldr_plural_category(&fr, 0), CldrPluralCategory::One);
        assert_eq!(cldr_plural_category(&fr, 1), CldrPluralCategory::One);
        assert_eq!(cldr_plural_category(&fr, 2), CldrPluralCategory::Other);
        assert_eq!(cldr_plural_category(&zh, 1), CldrPluralCategory::Other);
        assert_eq!(cldr_plural_category(&en, 1), CldrPluralCategory::One);
        assert_eq!(cldr_plural_category(&en, 2), CldrPluralCategory::Other);

        let forms = [
            (CldrPluralCategory::One, "{count} item"),
            (CldrPluralCategory::Other, "{count} items"),
        ];
        assert_eq!(format_plural_message(&en, 1, &forms).unwrap(), "1 item");
        assert_eq!(
            format_plural_message(&en, 1200, &forms).unwrap(),
            "1,200 items"
        );
        assert!(format_plural_message(&en, 2, &[(CldrPluralCategory::One, "{count}")]).is_err());
    }
}
