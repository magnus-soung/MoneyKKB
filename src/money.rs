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

/// The currencies listed first (and in this order) in the picker and in balances.
pub const CURRENCIES: [&str; 3] = ["PHP", "USD", "HKD"];

/// True for a 3-letter uppercase code such as "USD", which is the shape the database accepts.
pub fn is_currency_code(code: &str) -> bool {
    code.len() == 3 && code.bytes().all(|byte| byte.is_ascii_uppercase())
}

/// The symbol shown before an amount of this currency.
pub fn currency_symbol(currency: &str) -> &'static str {
    match currency {
        "PHP" => "₱",
        "USD" => "$",
        "HKD" => "HK$",
        "EUR" => "€",
        "GBP" => "£",
        "JPY" => "¥",
        "CNY" => "CN¥",
        "AUD" => "A$",
        "CAD" => "C$",
        "NZD" => "NZ$",
        "SGD" => "S$",
        "TWD" => "NT$",
        _ => "",
    }
}

/// An amount with its currency, e.g. 25050 PHP -> "₱250.50", -150 USD -> "-$1.50".
/// Unknown currencies are shown with their code after the amount.
pub fn format_money(cents: i64, currency: &str) -> String {
    let text = format_cents(cents);
    let (sign, digits) = match text.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", text.as_str()),
    };

    let symbol = currency_symbol(currency);

    if symbol.is_empty() {
        format!("{}{} {}", sign, digits, currency)
    } else {
        format!("{}{}{}", sign, symbol, digits)
    }
}

/// Converts centavos with an exchange rate: round(cents x rate).
/// This is the only place where floating point touches money, and it is rounded right away.
pub fn convert_cents(cents: i64, rate: f64) -> Result<i64, String> {
    if !rate.is_finite() || rate <= 0.0 {
        return Err("The exchange rate is not valid.".to_string());
    }

    let converted = (cents as f64 * rate).round();

    if !converted.is_finite() || converted.abs() >= 9.0e15 {
        return Err("That amount is too large to convert.".to_string());
    }

    Ok(converted as i64)
}

/// Converts every share with the same rate, then fixes rounding so the shares add up to `total`
/// exactly (the difference of a few centavos goes to the largest share).
pub fn convert_shares(shares: &[i64], rate: f64, total: i64) -> Result<Vec<i64>, String> {
    let mut converted = shares
        .iter()
        .map(|share| convert_cents(*share, rate))
        .collect::<Result<Vec<i64>, String>>()?;

    let difference = total - converted.iter().sum::<i64>();

    let largest = converted
        .iter()
        .enumerate()
        .max_by_key(|(_, value)| **value)
        .map(|(index, _)| index);

    if let Some(index) = largest {
        converted[index] += difference;

        if converted[index] < 0 {
            return Err("Could not split the converted amount.".to_string());
        }
    }

    Ok(converted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_currency_codes() {
        assert!(is_currency_code("EUR"));
        assert!(!is_currency_code("eur"));
        assert!(!is_currency_code("US"));
        assert!(!is_currency_code("USDT"));
        assert!(!is_currency_code("U$D"));
    }

    #[test]
    fn formats_other_currencies() {
        assert_eq!(format_money(1050, "EUR"), "€10.50");
        assert_eq!(format_money(100000, "JPY"), "¥1000.00");
        assert_eq!(format_money(100, "THB"), "1.00 THB");
    }

    #[test]
    fn formats_money_with_symbols() {
        assert_eq!(format_money(25050, "PHP"), "₱250.50");
        assert_eq!(format_money(1000, "USD"), "$10.00");
        assert_eq!(format_money(5, "HKD"), "HK$0.05");
        assert_eq!(format_money(-150, "USD"), "-$1.50");
        assert_eq!(format_money(100, "THB"), "1.00 THB");
    }

    #[test]
    fn converts_cents_with_a_rate() {
        assert_eq!(convert_cents(1000, 58.25), Ok(58250));
        assert_eq!(convert_cents(10000, 0.0172), Ok(172));
        assert!(convert_cents(100, 0.0).is_err());
        assert!(convert_cents(100, -1.0).is_err());
        assert!(convert_cents(100, f64::NAN).is_err());
    }

    #[test]
    fn converted_shares_add_up_to_the_total() {
        let total = convert_cents(10000, 58.25).unwrap();
        assert_eq!(
            convert_shares(&[3000, 7000], 58.25, total),
            Ok(vec![174750, 407750])
        );

        // Rounding each share can drift from the converted total; the largest share absorbs it.
        let total = convert_cents(3, 0.5).unwrap();
        let shares = convert_shares(&[1, 1, 1], 0.5, total).unwrap();
        assert_eq!(shares.iter().sum::<i64>(), total);
    }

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
