// Money helpers. All amounts are whole centavos (250.50 pesos = 25050), never floating point.
use std::collections::HashMap;

/// Turns text typed by a person into the smallest unit of a currency, using `digits` decimal
/// places: "250.50" with 2 digits is 25050, "1000" with 0 digits is 1000, "1.234" with 3 is 1234.
pub fn parse_amount(input: &str, digits: u32) -> Result<i64, String> {
    let text = input.trim();

    let (whole, fraction) = match text.split_once('.') {
        Some((whole, fraction)) => (whole, fraction),
        None => (text, ""),
    };

    let all_digits = |part: &str| part.chars().all(|c| c.is_ascii_digit());

    if whole.is_empty() || !all_digits(whole) || !all_digits(fraction) {
        return Err(if digits == 0 {
            "Enter a whole number like 250 (this currency has no decimals).".to_string()
        } else {
            "Enter the amount like 250 or 250.50 (digits and one dot only).".to_string()
        });
    }

    if fraction.len() > digits as usize {
        return Err(if digits == 0 {
            "This currency has no decimals. Enter a whole number.".to_string()
        } else {
            format!("Use at most {} decimal places.", digits)
        });
    }

    let too_large = || "That amount is too large.".to_string();

    let whole: i64 = whole.parse().map_err(|_| too_large())?;

    // "5" with 2 digits becomes "50" (fifty centavos), "" becomes "00".
    let fraction: i64 = if digits == 0 {
        0
    } else {
        format!("{:0<width$}", fraction, width = digits as usize)
            .parse()
            .map_err(|_| too_large())?
    };

    let minor = whole
        .checked_mul(10i64.pow(digits))
        .and_then(|value| value.checked_add(fraction))
        .ok_or_else(too_large)?;

    if minor <= 0 {
        return Err("The amount must be greater than zero.".to_string());
    }

    Ok(minor)
}

/// Turns text typed by a person, like "250" or "250.50", into centavos (2 decimal places).
#[allow(dead_code)] // convenient for 2-decimal currencies; the app itself uses parse_amount
pub fn parse_pesos_to_cents(input: &str) -> Result<i64, String> {
    parse_amount(input, 2)
}

/// Turns an amount in the smallest unit into text with `digits` decimal places,
/// e.g. 25050 with 2 digits -> "250.50", 1000 with 0 digits -> "1000". Negative values keep their sign.
pub fn format_amount(minor: i64, digits: u32) -> String {
    let sign = if minor < 0 { "-" } else { "" };
    let absolute = minor.unsigned_abs();

    if digits == 0 {
        return format!("{}{}", sign, absolute);
    }

    let scale = 10u64.pow(digits);

    format!(
        "{}{}.{:0width$}",
        sign,
        absolute / scale,
        absolute % scale,
        width = digits as usize
    )
}

/// Turns centavos into text without a currency symbol, e.g. 25050 -> "250.50".
#[allow(dead_code)] // convenient for 2-decimal currencies; the app itself uses format_amount
pub fn format_cents(cents: i64) -> String {
    format_amount(cents, 2)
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

/// How many decimal places a currency has (ISO 4217): yen has 0, most currencies 2, the Kuwaiti dinar 3.
/// Amounts are stored in the smallest unit (centavos, cents, yen, fils), so this decides how to read them.
pub fn minor_digits(currency: &str) -> u32 {
    match currency {
        "BIF" | "CLP" | "DJF" | "GNF" | "ISK" | "JPY" | "KMF" | "KRW" | "PYG" | "RWF" | "UGX"
        | "UYI" | "VND" | "VUV" | "XAF" | "XOF" | "XPF" => 0,
        "BHD" | "IQD" | "JOD" | "KWD" | "LYD" | "OMR" | "TND" => 3,
        "CLF" | "UYW" => 4,
        _ => 2,
    }
}

/// An amount with its currency, e.g. 25050 PHP -> "₱250.50", 1000 JPY -> "¥1000", -150 USD -> "-$1.50".
/// Unknown currencies are shown with their code after the amount.
pub fn format_money(minor: i64, currency: &str) -> String {
    let text = format_amount(minor, minor_digits(currency));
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

/// Converts an amount in the smallest unit of one currency into the smallest unit of another,
/// using the exchange rate for whole units: the result is rounded once.
/// This is the only place where floating point touches money.
pub fn convert_minor(
    amount: i64,
    rate: f64,
    from_digits: u32,
    to_digits: u32,
) -> Result<i64, String> {
    if !rate.is_finite() || rate <= 0.0 {
        return Err("The exchange rate is not valid.".to_string());
    }

    let scale = 10f64.powi(to_digits as i32 - from_digits as i32);
    let converted = (amount as f64 * rate * scale).round();

    if !converted.is_finite() || converted.abs() >= 9.0e15 {
        return Err("That amount is too large to convert.".to_string());
    }

    Ok(converted as i64)
}

/// Converts centavos with an exchange rate between two currencies that both use 2 decimals.
#[allow(dead_code)] // the app itself uses convert_minor
pub fn convert_cents(cents: i64, rate: f64) -> Result<i64, String> {
    convert_minor(cents, rate, 2, 2)
}

/// Converts every share with the same rate, then fixes rounding so the shares add up to `total`
/// exactly (the difference of a few units goes to the largest share).
pub fn convert_shares_minor(
    shares: &[i64],
    rate: f64,
    total: i64,
    from_digits: u32,
    to_digits: u32,
) -> Result<Vec<i64>, String> {
    let mut converted = shares
        .iter()
        .map(|share| convert_minor(*share, rate, from_digits, to_digits))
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

/// Same as `convert_shares_minor` for two currencies that both use 2 decimals.
#[allow(dead_code)] // the app itself uses convert_shares_minor
pub fn convert_shares(shares: &[i64], rate: f64, total: i64) -> Result<Vec<i64>, String> {
    convert_shares_minor(shares, rate, total, 2, 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_decimal_places() {
        assert_eq!(minor_digits("USD"), 2);
        assert_eq!(minor_digits("PHP"), 2);
        assert_eq!(minor_digits("JPY"), 0);
        assert_eq!(minor_digits("KRW"), 0);
        assert_eq!(minor_digits("KWD"), 3);
        assert_eq!(minor_digits("CLF"), 4);
    }

    #[test]
    fn parses_amounts_with_other_decimals() {
        assert_eq!(parse_amount("1000", 0), Ok(1000));
        assert_eq!(parse_amount("1000.", 0), Ok(1000));
        assert!(parse_amount("1000.5", 0).is_err());
        assert!(parse_amount("0", 0).is_err());
        assert_eq!(parse_amount("1.234", 3), Ok(1234));
        assert_eq!(parse_amount("1.2", 3), Ok(1200));
        assert!(parse_amount("1.2345", 3).is_err());
    }

    #[test]
    fn formats_amounts_with_other_decimals() {
        assert_eq!(format_amount(1234, 3), "1.234");
        assert_eq!(format_amount(5, 3), "0.005");
        assert_eq!(format_amount(1000, 0), "1000");
        assert_eq!(format_amount(-5, 3), "-0.005");
        assert_eq!(format_money(1234, "KWD"), "1.234 KWD");
    }

    #[test]
    fn converts_between_currencies_with_different_decimals() {
        // 100.00 PHP at 2.5 yen per peso = 250 yen
        assert_eq!(convert_minor(10000, 2.5, 2, 0), Ok(250));
        // 1000 yen at 0.4 pesos per yen = 400.00 PHP
        assert_eq!(convert_minor(1000, 0.4, 0, 2), Ok(40000));
        // 5.000 KWD at 12 pesos per dinar = 60.00 PHP
        assert_eq!(convert_minor(5000, 12.0, 3, 2), Ok(6000));
    }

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
        assert_eq!(format_money(1000, "JPY"), "¥1000");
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
