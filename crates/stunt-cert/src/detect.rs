//! Spotting personal data in columns nobody asked to mask.

use stunt_mask::check;
use trueup_core::Value;

/// Why a column looks personal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Email,
    Phone,
    Card,
    Iban,
    Tckn,
    /// The column's name says so (`email`, `surname`, `date_of_birth`, …).
    Name,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Email => "e-mail addresses",
            Kind::Phone => "phone numbers",
            Kind::Card => "card numbers (Luhn-valid)",
            Kind::Iban => "IBANs (check digits valid)",
            Kind::Tckn => "Turkish identity numbers (check digits valid)",
            Kind::Name => "a personal-data column name",
        }
    }
}

/// Column names that hold personal data whatever their values look like.
const NAME_HINTS: &[&str] = &[
    "email",
    "phone",
    "mobile",
    "gsm",
    "iban",
    "tckn",
    "tckimlik",
    "kimlikno",
    "ssn",
    "socialsecurity",
    "passport",
    "cardnumber",
    "creditcard",
    "firstname",
    "lastname",
    "surname",
    "fullname",
    "birthdate",
    "dateofbirth",
    "streetaddress",
    "homeaddress",
    "taxid",
    "nationalid",
];

pub fn name_hint(column: &str) -> bool {
    let n: String = column.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
    n == "dob" || NAME_HINTS.iter().any(|h| n.contains(h))
}

fn phone(s: &str) -> bool {
    let digits = s.chars().filter(char::is_ascii_digit).count();
    (10..=15).contains(&digits)
        && s.chars().all(|c| c.is_ascii_digit() || " +-().".contains(c))
        && s.trim_start().starts_with(['+', '0', '('])
}

/// What one value looks like, most specific first.
pub fn classify(value: &Value) -> Option<Kind> {
    let text = match value {
        Value::Text(s) => s.trim().to_owned(),
        Value::Int(i) if *i > 0 => i.to_string(),
        _ => return None,
    };
    if check::email(&text) {
        Some(Kind::Email)
    } else if check::iban(&text) {
        Some(Kind::Iban)
    } else if check::tckn(&text) {
        Some(Kind::Tckn)
    } else if check::luhn(&text) {
        Some(Kind::Card)
    } else if matches!(value, Value::Text(_)) && phone(&text) {
        Some(Kind::Phone)
    } else {
        None
    }
}

/// Share of non-null values that must look personal before a column is
/// flagged; random numbers pass Luhn one time in ten, TCKN one in a hundred.
pub const MIN_SHARE: f64 = 0.5;
/// And at least this many of them.
pub const MIN_HITS: usize = 3;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_classified() {
        let t = |s: &str| classify(&Value::Text(s.into()));
        assert_eq!(t("ayse@example.org"), Some(Kind::Email));
        assert_eq!(t("TR33 0006 1005 1978 6457 8413 26"), Some(Kind::Iban));
        assert_eq!(t("10000000146"), Some(Kind::Tckn));
        assert_eq!(classify(&Value::Int(10_000_000_146)), Some(Kind::Tckn));
        assert_eq!(t("4111-1111-1111-1111"), Some(Kind::Card));
        assert_eq!(t("+90 (000) 000 01 23"), Some(Kind::Phone));
        assert_eq!(t("0000 000 01 23"), Some(Kind::Phone));
        assert_eq!(t("Order 2026-11-04"), None);
        assert_eq!(classify(&Value::Int(42)), None);
    }

    #[test]
    fn names_are_hinted() {
        for n in ["email", "E_Mail", "customer_phone", "tc_kimlik_no", "date_of_birth", "DOB", "surname"] {
            assert!(name_hint(n), "{n}");
        }
        for n in ["name", "product_name", "created_at", "id", "doberman"] {
            assert!(!name_hint(n), "{n}");
        }
    }
}
