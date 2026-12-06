// Money helpers. All amounts are whole centavos (250.50 pesos = 25050), never floating point.

/// Turns text typed by a person, like "250" or "250.50", into centavos.
pub fn parse_pesos_to_cents(input: &str) -> Result<i64, String> {
    let text = input.trim();

    let (whole, fraction) = match text.split_once('.') {
        Some((whole, fraction)) => (whole, fraction),
        None => (text, ""),
    };

    let all_digits = |part: &str| part.chars().all(|c| c.is_ascii_digit());

    if whole.is_empty() || !all_digits(whole) || !all_digits(fraction) {
        return Err("Enter the amount like 250 or 250.50 (digits and one dot only).".to_string());
    }

    if fraction.len() > 2 {
        return Err("Use at most 2 decimal places.".to_string());
    }

    let too_large = || "That amount is too large.".to_string();

    let whole: i64 = whole.parse().map_err(|_| too_large())?;

    // "5" becomes "50" (fifty centavos), "" becomes "00".
    let fraction: i64 = format!("{:0<2}", fraction)
        .parse()
        .map_err(|_| too_large())?;

    let cents = whole
        .checked_mul(100)
        .and_then(|value| value.checked_add(fraction))
        .ok_or_else(too_large)?;

    if cents <= 0 {
        return Err("The amount must be greater than zero.".to_string());
    }

    Ok(cents)
}

/// Turns centavos into text without a currency symbol, e.g. 25050 -> "250.50".
/// Negative values keep their sign, which we will need for balances later.
pub fn format_cents(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let absolute = cents.unsigned_abs();

    format!("{}{}.{:02}", sign, absolute / 100, absolute % 100)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_amounts() {
        assert_eq!(parse_pesos_to_cents("250"), Ok(25000));
        assert_eq!(parse_pesos_to_cents("250.5"), Ok(25050));
        assert_eq!(parse_pesos_to_cents("250.50"), Ok(25050));
        assert_eq!(parse_pesos_to_cents("0.01"), Ok(1));
        assert_eq!(parse_pesos_to_cents("1."), Ok(100));
        assert_eq!(parse_pesos_to_cents("  12  "), Ok(1200));
    }

    #[test]
    fn rejects_bad_input() {
        for bad in [
            "",
            " ",
            "abc",
            "1.234",
            "1,250",
            "-5",
            "+5",
            "0",
            "0.00",
            ".5",
            "1.2.3",
            "99999999999999999999",
        ] {
            assert!(
                parse_pesos_to_cents(bad).is_err(),
                "should reject {:?}",
                bad
            );
        }
    }

    #[test]
    fn formats_cents() {
        assert_eq!(format_cents(25050), "250.50");
        assert_eq!(format_cents(5), "0.05");
        assert_eq!(format_cents(100), "1.00");
        assert_eq!(format_cents(-150), "-1.50");
    }
}
