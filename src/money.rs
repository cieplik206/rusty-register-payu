//! Amounts in paise. The core keeps totals with four decimals; PayU takes and reports rupees with
//! two. Everything the plugin compares is converted to whole paise first, never to floats.

use laravel::numeric::Decimal;

/// The only currency PayU India settles in.
pub const CURRENCY: &str = "INR";

/// A total of the core in paise, rounded half up as PHP's `round($total, 2)` did.
pub fn to_paise(amount: &Decimal) -> Option<i64> {
    let text = amount.with_scale(4).to_string();
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, "0000"));

    if whole.starts_with('-') {
        return None;
    }

    let whole: i64 = whole.parse().ok()?;
    let digits: Vec<i64> = fraction
        .chars()
        .map(|digit| digit.to_digit(10).map(i64::from))
        .collect::<Option<_>>()?;
    let paise = digits.first().copied().unwrap_or(0) * 10 + digits.get(1).copied().unwrap_or(0);
    let round_up = i64::from(digits.get(2).copied().unwrap_or(0) >= 5);

    whole.checked_mul(100)?.checked_add(paise + round_up)
}

/// An amount PayU reported (`"100.00"`, `"100.5"`, `"100"`), in paise. Anything else, a negative
/// amount or a fraction of a paisa included, is not an amount.
pub fn parse_paise(text: &str) -> Option<i64> {
    let text = text.trim();
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));

    if whole.is_empty() || !whole.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    if !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }

    let (paise, rest) = fraction.split_at(fraction.len().min(2));
    if rest.bytes().any(|byte| byte != b'0') {
        return None;
    }

    let paise: i64 = format!("{paise:0<2}").parse().ok()?;

    whole.parse::<i64>().ok()?.checked_mul(100)?.checked_add(paise)
}

/// Paise as the form posts them to PayU: rupees with two decimals.
pub fn format(paise: i64) -> String {
    format!("{}.{:02}", paise / 100, paise % 100)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decimal(text: &str) -> Decimal {
        text.parse().unwrap()
    }

    #[test]
    fn converts_totals_rounding_half_up() {
        assert_eq!(to_paise(&decimal("123.45")), Some(12345));
        assert_eq!(to_paise(&decimal("123.4500")), Some(12345));
        assert_eq!(to_paise(&decimal("10")), Some(1000));
        assert_eq!(to_paise(&decimal("100.125")), Some(10013));
        assert_eq!(to_paise(&decimal("19.9949")), Some(1999));
        assert_eq!(to_paise(&decimal("-1.00")), None);
    }

    #[test]
    fn parses_what_payu_reports() {
        assert_eq!(parse_paise("100.00"), Some(10000));
        assert_eq!(parse_paise("100.5"), Some(10050));
        assert_eq!(parse_paise("100"), Some(10000));
        assert_eq!(parse_paise(" 7.10 "), Some(710));
        assert_eq!(parse_paise("100.000"), Some(10000));
        assert_eq!(parse_paise("100.001"), None);
        assert_eq!(parse_paise("-1.00"), None);
        assert_eq!(parse_paise("1e3"), None);
        assert_eq!(parse_paise(""), None);
        assert_eq!(parse_paise("."), None);
    }

    #[test]
    fn formats_rupees_with_two_decimals() {
        assert_eq!(format(10050), "100.50");
        assert_eq!(format(7), "0.07");
        assert_eq!(format(100000), "1000.00");
    }
}
