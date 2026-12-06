// Money helpers. All amounts are whole centavos (250.50 pesos = 25050), never floating point.
use std::collections::HashMap;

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

/// Net balance per person in centavos.
/// Positive = the group owes them money, negative = they owe the group.
/// `expenses` holds (who paid, amount) and `splits` holds (who owes, amount).
pub fn compute_balances(
    expenses: &[(String, i64)],
    splits: &[(String, i64)],
) -> HashMap<String, i64> {
    let mut balances: HashMap<String, i64> = HashMap::new();

    for (payer, amount) in expenses {
        *balances.entry(payer.clone()).or_insert(0) += amount;
    }

    for (person, share) in splits {
        *balances.entry(person.clone()).or_insert(0) -= share;
    }

    balances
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

    #[test]
    fn balances_for_one_equal_split() {
        // A paid 100.00, split equally between A and B.
        let expenses = vec![("A".to_string(), 10000)];
        let splits = vec![("A".to_string(), 5000), ("B".to_string(), 5000)];

        let balances = compute_balances(&expenses, &splits);

        assert_eq!(balances["A"], 5000);
        assert_eq!(balances["B"], -5000);
    }

    #[test]
    fn balances_always_add_up_to_zero() {
        // A paid 100.00 split three ways (33.34 / 33.33 / 33.33),
        // then B paid 30.00 split between A and C.
        let expenses = vec![("A".to_string(), 10000), ("B".to_string(), 3000)];
        let splits = vec![
            ("A".to_string(), 3334),
            ("B".to_string(), 3333),
            ("C".to_string(), 3333),
            ("A".to_string(), 1500),
            ("C".to_string(), 1500),
        ];

        let balances = compute_balances(&expenses, &splits);

        assert_eq!(balances.values().sum::<i64>(), 0);
        assert_eq!(balances["A"], 5166);
        assert_eq!(balances["B"], -333);
        assert_eq!(balances["C"], -4833);
    }
}
