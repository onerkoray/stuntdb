//! Deterministic, format-preserving masking.
//!
//! Every rule draws its randomness from HMAC-SHA256 keyed with the user's
//! masking key, over the rule's family name and the original value. So the
//! same value masked by the same rule gives the same result in every table,
//! every run and every database: joins on masked columns keep working, and a
//! refresh next month produces the same fake values. Without the key the
//! mapping cannot be reproduced or reversed.

use std::fmt;
use std::str::FromStr;

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use trueup_core::Value;

type HmacSha256 = Hmac<Sha256>;

/// Shortest key accepted, in bytes.
pub const MIN_KEY_LEN: usize = 16;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum MaskError {
    #[error("the masking key must be at least {MIN_KEY_LEN} bytes")]
    ShortKey,
    #[error(
        "unknown mask rule `{0}` (expected keep, null, const:<text>, hash[:<len>], email, first_name, last_name, full_name, digits, luhn, iban or tckn)"
    )]
    UnknownRule(String),
    #[error("rule `{rule}` cannot mask a {kind} value")]
    Unsupported { rule: String, kind: &'static str },
    #[error("the value is not an IBAN")]
    NotIban,
}

pub type Result<T, E = MaskError> = std::result::Result<T, E>;

/// How one column is masked.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Rule {
    /// Copied as is.
    Keep,
    /// Always NULL.
    Null,
    /// The same text for every row.
    Const(String),
    /// Hex digest of the given length (text) or a 53-bit number (integers).
    Hash(usize),
    /// `first.last.xxxxxx@example.com`, with a hex tag of the given length
    /// (6 by default). Distinct inputs can collide in a large table; the
    /// certificate's uniqueness check reports it, and a longer tag
    /// (`email:12`) makes it negligible. The tag's first six digits are the
    /// same at every length, so `email` and `email:12` agree on a prefix.
    Email(usize),
    FirstName,
    LastName,
    FullName,
    /// Every digit replaced, everything else kept: phone numbers, national
    /// IDs, postcodes. A leading non-zero digit stays non-zero.
    Digits,
    /// [`Rule::Digits`], then the last digit fixed so the Luhn check passes
    /// (card numbers, many national IDs).
    Luhn,
    /// Country code and spacing kept, the rest replaced, check digits
    /// recomputed so the result is a valid IBAN.
    Iban,
    /// A valid Turkish identity number (T.C. Kimlik No): eleven digits,
    /// first non-zero, both check digits correct.
    Tckn,
}

impl Rule {
    /// Family name: values masked by rules of one family agree.
    fn domain(&self) -> &'static str {
        match self {
            Rule::Keep => "keep",
            Rule::Null => "null",
            Rule::Const(_) => "const",
            Rule::Hash(_) => "hash",
            Rule::Email(_) => "email",
            Rule::FirstName => "first_name",
            Rule::LastName => "last_name",
            Rule::FullName => "full_name",
            Rule::Digits => "digits",
            Rule::Luhn => "luhn",
            Rule::Iban => "iban",
            Rule::Tckn => "tckn",
        }
    }

    /// Whether the rule replaces values (everything except `keep`).
    pub fn masks(&self) -> bool {
        *self != Rule::Keep
    }
}

impl FromStr for Rule {
    type Err = MaskError;

    fn from_str(s: &str) -> Result<Self> {
        let (head, arg) = match s.split_once(':') {
            Some((h, a)) => (h.trim(), Some(a)),
            None => (s.trim(), None),
        };
        let rule = match (head, arg) {
            ("keep", None) => Rule::Keep,
            ("null", None) => Rule::Null,
            ("const", Some(text)) => Rule::Const(text.to_owned()),
            ("hash", None) => Rule::Hash(16),
            ("hash", Some(n)) => match n.trim().parse::<usize>() {
                Ok(n) if (4..=64).contains(&n) => Rule::Hash(n),
                _ => return Err(MaskError::UnknownRule(s.to_owned())),
            },
            ("email", None) => Rule::Email(6),
            ("email", Some(n)) => match n.trim().parse::<usize>() {
                Ok(n) if (6..=32).contains(&n) => Rule::Email(n),
                _ => return Err(MaskError::UnknownRule(s.to_owned())),
            },
            ("first_name", None) => Rule::FirstName,
            ("last_name", None) => Rule::LastName,
            ("full_name", None) => Rule::FullName,
            ("digits", None) => Rule::Digits,
            ("luhn", None) => Rule::Luhn,
            ("iban", None) => Rule::Iban,
            ("tckn", None) => Rule::Tckn,
            _ => return Err(MaskError::UnknownRule(s.to_owned())),
        };
        Ok(rule)
    }
}

impl fmt::Display for Rule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Rule::Const(text) => write!(f, "const:{text}"),
            Rule::Hash(16) => f.write_str("hash"),
            Rule::Hash(n) => write!(f, "hash:{n}"),
            Rule::Email(6) => f.write_str("email"),
            Rule::Email(n) => write!(f, "email:{n}"),
            other => f.write_str(other.domain()),
        }
    }
}

/// Applies rules with one key.
#[derive(Clone)]
pub struct Masker {
    key: Vec<u8>,
}

impl fmt::Debug for Masker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Masker").field("key_id", &self.key_id()).finish()
    }
}

impl Masker {
    pub fn new(key: &[u8]) -> Result<Self> {
        if key.len() < MIN_KEY_LEN {
            return Err(MaskError::ShortKey);
        }
        Ok(Self { key: key.to_vec() })
    }

    /// A keyed digest of a value, for checking that no source value
    /// survives in a copy without keeping the values themselves.
    pub fn digest(&self, text: &str) -> [u8; 16] {
        let block = Stream::new(&self.key, "leak", text.as_bytes()).block();
        let mut out = [0u8; 16];
        out.copy_from_slice(&block[..16]);
        out
    }

    /// A public name for the key: lets a report say which key masked a copy
    /// without revealing the key.
    pub fn key_id(&self) -> String {
        hex::encode(&Stream::new(&self.key, "key-id", b"").block()[..6])
    }

    /// Masks one value. NULL stays NULL under every rule.
    pub fn apply(&self, rule: &Rule, value: &Value) -> Result<Value> {
        if matches!(value, Value::Null) || *rule == Rule::Keep {
            return Ok(value.clone());
        }
        let unsupported = || MaskError::Unsupported { rule: rule.to_string(), kind: kind(value) };
        let input = match value {
            Value::Text(s) => s.clone(),
            Value::Int(i) => i.to_string(),
            _ if matches!(rule, Rule::Null | Rule::Const(_)) => String::new(),
            _ => return Err(unsupported()),
        };
        let mut st = Stream::new(&self.key, rule.domain(), input.as_bytes());
        let text = |s: String| Ok(Value::Text(s));
        match (rule, value) {
            (Rule::Keep, _) => Ok(value.clone()),
            (Rule::Null, _) => Ok(Value::Null),
            (Rule::Const(c), _) => text(c.clone()),
            (Rule::Hash(n), Value::Text(_)) => {
                let mut out = String::new();
                while out.len() < *n {
                    out.push_str(&hex::encode(st.block()));
                }
                out.truncate(*n);
                text(out)
            }
            (Rule::Hash(_), Value::Int(_)) => Ok(Value::Int(i128::from(st.next_u64() & ((1 << 53) - 1)))),
            (Rule::Email(n), Value::Text(_)) => {
                let first = pick(&mut st, FIRST).to_ascii_lowercase();
                let last = pick(&mut st, LAST).to_ascii_lowercase();
                let mut tag = hex::encode(st.block());
                tag.truncate(*n);
                text(format!("{first}.{last}.{tag}@example.com"))
            }
            (Rule::FirstName, Value::Text(_)) => text(pick(&mut st, FIRST).to_owned()),
            (Rule::LastName, Value::Text(_)) => text(pick(&mut st, LAST).to_owned()),
            (Rule::FullName, Value::Text(_)) => {
                let first = pick(&mut st, FIRST);
                text(format!("{first} {}", pick(&mut st, LAST)))
            }
            (Rule::Digits, Value::Text(s)) => text(digits(s, &mut st)),
            (Rule::Luhn, Value::Text(s)) => text(luhn(digits(s, &mut st))),
            (Rule::Digits | Rule::Luhn, Value::Int(i)) => {
                let masked = digits(&i.unsigned_abs().to_string(), &mut st);
                let masked = if *rule == Rule::Luhn { luhn(masked) } else { masked };
                let n: i128 = masked.parse().map_err(|_| unsupported())?;
                Ok(Value::Int(if *i < 0 { -n } else { n }))
            }
            (Rule::Iban, Value::Text(s)) => iban(s, &mut st).map(Value::Text),
            (Rule::Tckn, Value::Text(_)) => text(tckn(&mut st)),
            (Rule::Tckn, Value::Int(_)) => tckn(&mut st).parse().map(Value::Int).map_err(|_| unsupported()),
            _ => Err(unsupported()),
        }
    }
}

fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Int(_) => "integer",
        Value::Decimal(_) => "decimal",
        Value::Float(_) => "float",
        Value::Text(_) => "text",
        Value::Bytes(_) => "binary",
        Value::Date(_) => "date",
        Value::Time(_) => "time",
        Value::Timestamp(_) | Value::TimestampTz(_) => "timestamp",
        Value::Uuid(_) => "uuid",
        Value::Json(_) => "json",
        Value::Other { .. } => "other",
    }
}

/// Counter-mode HMAC: an endless, keyed, deterministic byte stream.
struct Stream {
    mac: HmacSha256,
    counter: u32,
    buf: [u8; 32],
    pos: usize,
}

impl Stream {
    fn new(key: &[u8], domain: &str, input: &[u8]) -> Self {
        // `new_from_slice` accepts any key length for HMAC.
        let mut mac = <HmacSha256 as KeyInit>::new_from_slice(key).unwrap_or_else(|_| unreachable!());
        mac.update(b"stunt/1\0");
        mac.update(domain.as_bytes());
        mac.update(b"\0");
        mac.update(input);
        Self { mac, counter: 0, buf: [0; 32], pos: 32 }
    }

    fn block(&mut self) -> [u8; 32] {
        let mut mac = self.mac.clone();
        mac.update(&self.counter.to_be_bytes());
        self.counter += 1;
        mac.finalize().into_bytes().into()
    }

    fn next_u64(&mut self) -> u64 {
        if self.pos + 8 > 32 {
            self.buf = self.block();
            self.pos = 0;
        }
        let mut b = [0u8; 8];
        b.copy_from_slice(&self.buf[self.pos..self.pos + 8]);
        self.pos += 8;
        u64::from_be_bytes(b)
    }

    /// Uniform in `0..n` (bias below 2⁻⁵⁰ for the small `n` used here).
    fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }
}

/// Whether `s` is a name the name rules can produce (so it proves nothing
/// when it also appears in the source).
pub fn is_generated_name(s: &str) -> bool {
    s.split(' ').all(|part| FIRST.contains(&part) || LAST.contains(&part))
}

fn pick<'a>(st: &mut Stream, list: &[&'a str]) -> &'a str {
    list[st.below(list.len() as u64) as usize]
}

fn digit(n: u64) -> char {
    char::from(b'0' + n as u8)
}

fn digits(s: &str, st: &mut Stream) -> String {
    let mut first = true;
    s.chars()
        .map(|c| {
            if !c.is_ascii_digit() {
                return c;
            }
            let keep_nonzero = first && c != '0';
            first = false;
            if keep_nonzero { digit(1 + st.below(9)) } else { digit(st.below(10)) }
        })
        .collect()
}

/// Rewrites the last digit so the digits pass the Luhn check.
fn luhn(s: String) -> String {
    let positions: Vec<usize> = s.char_indices().filter(|(_, c)| c.is_ascii_digit()).map(|(i, _)| i).collect();
    let Some((&last, payload)) = positions.split_last() else { return s };
    let bytes = s.as_bytes();
    let sum: u32 = payload
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &p)| {
            let d = u32::from(bytes[p] - b'0');
            if i % 2 == 0 {
                let x = d * 2;
                if x > 9 { x - 9 } else { x }
            } else {
                d
            }
        })
        .sum();
    let check = (10 - sum % 10) % 10;
    let mut out = s.into_bytes();
    out[last] = b'0' + check as u8;
    String::from_utf8(out).unwrap_or_default()
}

fn tckn(st: &mut Stream) -> String {
    let mut d: Vec<u32> = Vec::with_capacity(11);
    d.push(1 + st.below(9) as u32);
    for _ in 1..9 {
        d.push(st.below(10) as u32);
    }
    let (c10, c11) = check::tckn_digits(&d);
    d.push(c10);
    d.push(c11);
    d.iter().map(|&x| digit(u64::from(x))).collect()
}

fn iban(s: &str, st: &mut Stream) -> Result<String> {
    let bad = || MaskError::NotIban;
    let compact: Vec<(usize, char)> = s.char_indices().filter(|(_, c)| !c.is_whitespace()).collect();
    if compact.len() < 5
        || !compact[..2].iter().all(|(_, c)| c.is_ascii_alphabetic())
        || !compact[2..4].iter().all(|(_, c)| c.is_ascii_digit())
        || !compact[4..].iter().all(|(_, c)| c.is_ascii_alphanumeric())
    {
        return Err(bad());
    }
    let mut chars: Vec<char> = s.chars().collect();
    // Byte offsets of an ASCII-only IBAN equal char offsets once whitespace
    // is ASCII; map through char positions to stay correct regardless.
    let index: Vec<usize> = s.char_indices().map(|(i, _)| i).collect();
    let at = |byte: usize| index.iter().position(|&i| i == byte).unwrap_or(0);
    for &(byte, c) in &compact[4..] {
        chars[at(byte)] = if c.is_ascii_digit() { digit(st.below(10)) } else { char::from(b'A' + st.below(26) as u8) };
    }
    let country: String = compact[..2].iter().map(|(_, c)| c.to_ascii_uppercase()).collect();
    let bban: String = compact[4..].iter().map(|&(b, _)| chars[at(b)]).collect();
    let mut rem: u32 = 0;
    for c in bban.chars().chain(country.chars()).chain("00".chars()) {
        let v = c.to_digit(36).ok_or_else(bad)?;
        rem = if v >= 10 { (rem * 100 + v) % 97 } else { (rem * 10 + v) % 97 };
    }
    let check = 98 - rem;
    chars[at(compact[2].0)] = digit(u64::from(check / 10));
    chars[at(compact[3].0)] = digit(u64::from(check % 10));
    Ok(chars.into_iter().collect())
}

/// Validators for the formats the rules produce, also used to spot
/// personal data that was left unmasked.
pub mod check {
    /// Digits of `s` pass the Luhn check (13 to 19 digits).
    pub fn luhn(s: &str) -> bool {
        let d: Vec<u32> = s.chars().filter_map(|c| c.to_digit(10)).collect();
        if !(13..=19).contains(&d.len()) || s.chars().any(|c| !(c.is_ascii_digit() || c == ' ' || c == '-')) {
            return false;
        }
        let sum: u32 = d
            .iter()
            .rev()
            .enumerate()
            .map(|(i, &x)| {
                if i % 2 == 1 {
                    let y = x * 2;
                    if y > 9 { y - 9 } else { y }
                } else {
                    x
                }
            })
            .sum();
        sum.is_multiple_of(10)
    }

    /// A well-formed IBAN with correct check digits.
    pub fn iban(s: &str) -> bool {
        let c: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
        if !(15..=34).contains(&c.len())
            || !c[..2].iter().all(char::is_ascii_uppercase)
            || !c[2..4].iter().all(char::is_ascii_digit)
            || !c[4..].iter().all(|ch| ch.is_ascii_digit() || ch.is_ascii_uppercase())
        {
            return false;
        }
        let mut rem = 0u32;
        for ch in c[4..].iter().chain(&c[..4]) {
            let Some(v) = ch.to_digit(36) else { return false };
            rem = if v >= 10 { (rem * 100 + v) % 97 } else { (rem * 10 + v) % 97 };
        }
        rem == 1
    }

    /// Check digits 10 and 11 of a Turkish identity number from its first nine.
    pub(crate) fn tckn_digits(d: &[u32]) -> (u32, u32) {
        let odd = d[0] + d[2] + d[4] + d[6] + d[8];
        let even = d[1] + d[3] + d[5] + d[7];
        let c10 = (odd * 7 + 10 * 9 - even) % 10;
        let c11 = (d[..9].iter().sum::<u32>() + c10) % 10;
        (c10, c11)
    }

    /// A valid Turkish identity number.
    pub fn tckn(s: &str) -> bool {
        let d: Vec<u32> = s.chars().filter_map(|c| c.to_digit(10)).collect();
        d.len() == 11 && s.len() == 11 && d[0] != 0 && tckn_digits(&d[..9]) == (d[9], d[10])
    }

    /// `local@example.test` with no spaces.
    pub fn email(s: &str) -> bool {
        let Some((local, domain)) = s.split_once('@') else { return false };
        !local.is_empty()
            && !s.contains(char::is_whitespace)
            && !domain.contains('@')
            && domain.split('.').count() >= 2
            && domain.split('.').all(|p| !p.is_empty())
    }
}

const FIRST: &[&str] = &[
    "Ada", "Aylin", "Bora", "Can", "Cem", "Defne", "Deniz", "Ece", "Elif", "Emre", "Eren", "Ilker", "Kaan", "Lale",
    "Mert", "Nazli", "Oya", "Selin", "Sinan", "Tarik", "Umut", "Yusuf", "Zeynep", "Alice", "Amara", "Ana", "Arjun",
    "Ben", "Chen", "Clara", "Daniel", "Elena", "Farah", "Hana", "Ivan", "Jonas", "Kenji", "Leila", "Lucas", "Maya",
    "Mateo", "Nina", "Omar", "Priya", "Rosa", "Sven", "Tomas", "Yara",
];

const LAST: &[&str] = &[
    "Acar", "Aksoy", "Arslan", "Aydin", "Bayram", "Celik", "Demir", "Dogan", "Erdem", "Gunes", "Kaya", "Kilic",
    "Korkmaz", "Ozturk", "Polat", "Sahin", "Tekin", "Uysal", "Yalcin", "Yildiz", "Anders", "Baker", "Costa", "Dubois",
    "Eriksen", "Fischer", "Garcia", "Haddad", "Ito", "Jensen", "Kowalski", "Larsen", "Moreau", "Novak", "Okafor",
    "Patel", "Quinn", "Rossi", "Silva", "Tanaka", "Ueda", "Varga", "Weber", "Xu", "Young", "Zimmer", "Lind", "Morales",
];

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const GOLDEN: [&str; 9] = [
        "0fc255778883",
        "hana.kowalski.622155@example.com",
        "Selin Korkmaz",
        "+53 996 007 53 36",
        "6801 3577 8271 2857",
        "TR973932455877959434997734",
        "21420905980",
        "406bf86f84fc",
        "1cd37305be00eb16fb0e9d1346c65db8",
    ];

    fn m() -> Masker {
        Masker::new(b"0123456789abcdef0123").unwrap()
    }

    fn text(v: Value) -> String {
        match v {
            Value::Text(s) => s,
            other => panic!("not text: {other:?}"),
        }
    }

    fn luhn_ok(s: &str) -> bool {
        let d: Vec<u32> = s.chars().filter_map(|c| c.to_digit(10)).collect();
        let sum: u32 = d
            .iter()
            .rev()
            .enumerate()
            .map(|(i, &x)| {
                if i % 2 == 1 {
                    let y = x * 2;
                    if y > 9 { y - 9 } else { y }
                } else {
                    x
                }
            })
            .sum();
        sum.is_multiple_of(10)
    }

    fn iban_ok(s: &str) -> bool {
        let c: String = s.chars().filter(|c| !c.is_whitespace()).collect();
        let r: String = c[4..].chars().chain(c[..4].chars()).collect();
        let mut rem = 0u32;
        for ch in r.chars() {
            let v = ch.to_digit(36).unwrap();
            rem = if v >= 10 { (rem * 100 + v) % 97 } else { (rem * 10 + v) % 97 };
        }
        rem == 1
    }

    #[test]
    fn rules_round_trip_through_text() {
        for s in [
            "keep",
            "null",
            "const:n/a",
            "hash",
            "hash:8",
            "email",
            "email:12",
            "full_name",
            "digits",
            "luhn",
            "iban",
            "tckn",
        ] {
            assert_eq!(s.parse::<Rule>().unwrap().to_string(), s);
        }
        assert!("hash:2".parse::<Rule>().is_err());
        assert!("phone".parse::<Rule>().is_err());
    }

    /// Masks are a promise across versions: a copy refreshed after an upgrade
    /// must match the one made before it. These values must never change.
    #[test]
    fn masks_are_stable_across_releases() {
        let m = Masker::new(b"stunt golden key 0001").unwrap();
        let t = |rule: Rule, v: &str| text(m.apply(&rule, &Value::Text(v.into())).unwrap());
        let got = [
            m.key_id(),
            t(Rule::Email(6), "ayse@example.org"),
            t(Rule::FullName, "Ayşe Yılmaz"),
            t(Rule::Digits, "+90 000 000 01 23"),
            t(Rule::Luhn, "4111 1111 1111 1111"),
            t(Rule::Iban, "TR330006100519786457841326"),
            t(Rule::Tckn, "10000000146"),
            t(Rule::Hash(12), "ayse"),
            hex::encode(m.digest("ayse@example.org")),
        ];
        assert_eq!(got, GOLDEN, "{got:#?}");
    }

    #[test]
    fn longer_email_tags_extend_the_default() {
        let v = Value::Text("ayse@example.org".into());
        let short = text(m().apply(&Rule::Email(6), &v).unwrap());
        let long = text(m().apply(&Rule::Email(12), &v).unwrap());
        let (s, l) = (short.split('@').next().unwrap(), long.split('@').next().unwrap());
        assert_eq!(l.len(), s.len() + 6);
        assert!(l.starts_with(s), "{s} / {l}");
        assert!("email:5".parse::<Rule>().is_err() && "email:33".parse::<Rule>().is_err());
    }

    #[test]
    fn short_keys_are_refused() {
        assert_eq!(Masker::new(b"short").unwrap_err(), MaskError::ShortKey);
    }

    #[test]
    fn same_key_and_value_give_the_same_mask() {
        let v = Value::Text("koray@example.org".into());
        assert_eq!(m().apply(&Rule::Email(6), &v), m().apply(&Rule::Email(6), &v));
        let other = Masker::new(b"another key, 16+ bytes").unwrap();
        assert_ne!(m().apply(&Rule::Email(6), &v), other.apply(&Rule::Email(6), &v));
        assert_ne!(m().key_id(), other.key_id());
        assert_eq!(m().key_id().len(), 12);
    }

    #[test]
    fn null_stays_null() {
        for rule in [Rule::Email(6), Rule::Const("x".into()), Rule::Iban, Rule::Hash(8)] {
            assert_eq!(m().apply(&rule, &Value::Null).unwrap(), Value::Null);
        }
    }

    #[test]
    fn digits_keep_the_format() {
        let out = text(m().apply(&Rule::Digits, &Value::Text("+90 (000) 000-01 23".into())).unwrap());
        assert_eq!(out.len(), "+90 (000) 000-01 23".len());
        assert!(out.starts_with('+') && out.as_bytes()[1] != b'0');
        assert_eq!(out.chars().filter(char::is_ascii_digit).count(), 12);
        assert_ne!(out, "+90 (000) 000-01 23");
        let Value::Int(n) = m().apply(&Rule::Digits, &Value::Int(-40_017)).unwrap() else { panic!() };
        assert!((-99_999..=-10_000).contains(&n));
    }

    #[test]
    fn luhn_results_validate() {
        for card in ["4111 1111 1111 1111", "5500-0000-0000-0004", "10000000146"] {
            let out = text(m().apply(&Rule::Luhn, &Value::Text(card.into())).unwrap());
            assert!(luhn_ok(&out), "{out}");
            assert_eq!(out.len(), card.len());
        }
        let Value::Int(n) = m().apply(&Rule::Luhn, &Value::Int(79_927_398_713)).unwrap() else { panic!() };
        assert!(luhn_ok(&n.to_string()));
    }

    #[test]
    fn ibans_stay_valid_and_keep_their_country() {
        assert!(iban_ok("GB82 WEST 1234 5698 7654 32"));
        for iban in ["GB82 WEST 1234 5698 7654 32", "TR330006100519786457841326", "DE89370400440532013000"] {
            let out = text(m().apply(&Rule::Iban, &Value::Text(iban.into())).unwrap());
            assert!(iban_ok(&out), "{out}");
            assert_eq!(&out[..2], &iban[..2]);
            assert_eq!(out.len(), iban.len());
            assert_ne!(out, iban);
        }
        assert!(matches!(m().apply(&Rule::Iban, &Value::Text("not one".into())), Err(MaskError::NotIban)));
    }

    #[test]
    fn names_and_hashes() {
        let v = Value::Text("Koray Öner".into());
        let full = text(m().apply(&Rule::FullName, &v).unwrap());
        assert_eq!(full.split(' ').count(), 2);
        assert_eq!(text(m().apply(&Rule::Hash(40), &v).unwrap()).len(), 40);
        let email = text(m().apply(&Rule::Email(6), &v).unwrap());
        assert!(email.ends_with("@example.com") && email.matches('.').count() == 3, "{email}");
    }

    #[test]
    fn tckn_rule_and_validators() {
        assert!(check::tckn("10000000146"));
        assert!(!check::tckn("10000000147"));
        for v in [Value::Text("12345678950".into()), Value::Int(98_765_432_108)] {
            let out = m().apply(&Rule::Tckn, &v).unwrap();
            let s = match out {
                Value::Text(s) => s,
                Value::Int(n) => n.to_string(),
                _ => panic!(),
            };
            assert!(check::tckn(&s), "{s}");
        }
        assert!(check::luhn("4111 1111 1111 1111") && !check::luhn("4111 1111 1111 1112"));
        assert!(check::iban("GB82 WEST 1234 5698 7654 32") && !check::iban("GB83 WEST 1234 5698 7654 32"));
        assert!(check::email("a.b@example.com") && !check::email("a b@example.com") && !check::email("x@y"));
        assert!(is_generated_name("Elif Kaya") && !is_generated_name("Koray Öner"));
        assert_ne!(m().digest("x"), m().digest("y"));
    }

    #[test]
    fn unsupported_types_are_reported() {
        let err = m().apply(&Rule::Email(6), &Value::Bool(true)).unwrap_err();
        assert_eq!(err, MaskError::Unsupported { rule: "email".into(), kind: "boolean" });
        assert_eq!(m().apply(&Rule::Null, &Value::Bool(true)).unwrap(), Value::Null);
    }
}
