//! Removing personal data from page text before the AI provider sees it.

use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Pii {
    /// Payment card numbers (checked with the Luhn checksum).
    Card,
    /// International bank account numbers (checked with mod-97).
    Iban,
    /// US social security numbers.
    Ssn,
    /// API keys, access tokens, private keys.
    Secret,
    Email,
    Phone,
}

impl Pii {
    /// The name used in policy files.
    pub fn key(self) -> &'static str {
        match self {
            Pii::Card => "card",
            Pii::Iban => "iban",
            Pii::Ssn => "ssn",
            Pii::Secret => "secret",
            Pii::Email => "email",
            Pii::Phone => "phone",
        }
    }
}

static CARD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:\d[ -]?){12,18}\d\b").unwrap());
static IBAN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b[A-Z]{2}\d{2}(?: ?[A-Z0-9]){11,30}\b").unwrap());
static SSN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d{3}-\d{2}-\d{4}\b").unwrap());
static SECRET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z ]*PRIVATE KEY-----|$)",
        r"|\b(?:sk-(?:proj-|ant-)?[A-Za-z0-9_-]{20,}",
        r"|[sr]k_live_[A-Za-z0-9]{16,}",
        r"|gh[pousr]_[A-Za-z0-9]{30,}",
        r"|github_pat_[A-Za-z0-9_]{40,}",
        r"|AKIA[0-9A-Z]{16}",
        r"|xox[abprs]-[A-Za-z0-9-]{10,}",
        r"|AIza[0-9A-Za-z_-]{35}",
        r"|eyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,})"
    ))
    .unwrap()
});
static EMAIL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b").unwrap());
// Only clearly phone-shaped numbers: "+<country> ...", "(415) 555-0132" or
// "415-555-0132". Bare digit runs are left alone (order numbers, IDs).
static PHONE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:\+\d{1,3}[ .-]?\(?\d{1,4}\)?(?:[ .-]?\d{2,4}){2,4}|\(\d{2,4}\) ?\d{3,4}[ .-]\d{3,4}|\b\d{3}[.-]\d{3}[.-]\d{4})\b")
        .unwrap()
});

#[derive(Clone, Debug, Default)]
pub struct Redactor {
    kinds: Vec<Pii>,
}

impl Redactor {
    pub fn new(kinds: &[Pii]) -> Self {
        Self { kinds: kinds.to_vec() }
    }

    /// Returns the redacted text and how many items were removed.
    pub fn redact(&self, text: &str) -> (String, usize) {
        let mut out = text.to_string();
        let mut count = 0;
        // Secrets first: tokens can contain digit runs that look like cards.
        for kind in [Pii::Secret, Pii::Card, Pii::Iban, Pii::Ssn, Pii::Email, Pii::Phone] {
            if !self.kinds.contains(&kind) {
                continue;
            }
            let (re, f): (&Regex, fn(&str) -> Option<String>) = match kind {
                Pii::Secret => (&SECRET, |_| Some("[secret]".into())),
                Pii::Card => (&CARD, card),
                Pii::Iban => (&IBAN, iban),
                Pii::Ssn => (&SSN, |_| Some("[ssn]".into())),
                Pii::Email => (&EMAIL, |_| Some("[email]".into())),
                Pii::Phone => (&PHONE, phone),
            };
            out = re
                .replace_all(&out, |c: &Captures| match f(&c[0]) {
                    Some(r) => {
                        count += 1;
                        r
                    }
                    None => c[0].to_string(),
                })
                .into_owned();
        }
        (out, count)
    }
}

fn digits(s: &str) -> Vec<u32> {
    s.chars().filter_map(|c| c.to_digit(10)).collect()
}

fn card(s: &str) -> Option<String> {
    let d = digits(s);
    if !(13..=19).contains(&d.len()) || !luhn(&d) {
        return None;
    }
    let last: String = d[d.len() - 4..].iter().map(|n| char::from_digit(*n, 10).unwrap()).collect();
    Some(format!("[card ••••{last}]"))
}

fn luhn(d: &[u32]) -> bool {
    let sum: u32 = d
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &n)| {
            if i % 2 == 1 {
                let x = n * 2;
                if x > 9 { x - 9 } else { x }
            } else {
                n
            }
        })
        .sum();
    sum.is_multiple_of(10)
}

fn iban(s: &str) -> Option<String> {
    let compact: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    if !(15..=34).contains(&compact.len()) {
        return None;
    }
    let rearranged = format!("{}{}", &compact[4..], &compact[..4]);
    let mut rem: u32 = 0;
    for c in rearranged.chars() {
        let v = c.to_digit(36)?;
        for digit in v.to_string().chars() {
            rem = (rem * 10 + digit.to_digit(10)?) % 97;
        }
    }
    (rem == 1).then(|| "[iban]".to_string())
}

fn phone(s: &str) -> Option<String> {
    let n = digits(s).len();
    (9..=15).contains(&n).then(|| "[phone]".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Redactor {
        Redactor::new(&[Pii::Card, Pii::Iban, Pii::Ssn, Pii::Secret, Pii::Email, Pii::Phone])
    }

    #[test]
    fn cards_need_a_valid_checksum() {
        let (t, n) = all().redact("Visa 4242 4242 4242 4242, order 1234 5678 9012 3456, [100001] input");
        assert_eq!(t, "Visa [card ••••4242], order 1234 5678 9012 3456, [100001] input");
        assert_eq!(n, 1);
    }

    #[test]
    fn iban_ssn_email_phone_secret() {
        let r = all();
        assert_eq!(r.redact("IBAN DE89 3704 0044 0532 0130 00 ok").0, "IBAN [iban] ok");
        assert_eq!(r.redact("IBAN DE00 3704 0044 0532 0130 00 bad").0, "IBAN DE00 3704 0044 0532 0130 00 bad");
        assert_eq!(r.redact("SSN 123-45-6789").0, "SSN [ssn]");
        assert_eq!(r.redact("mail jane.doe+x@mail.example.org now").0, "mail [email] now");
        assert_eq!(r.redact("call +1 415-555-0132 today").0, "call [phone] today");
        assert_eq!(r.redact("or (415) 555-0132, or 415.555.0132").0, "or [phone], or [phone]");
        assert_eq!(r.redact("key sk-proj-abcdefghijklmnopqrstuvwxyz123456 end").0, "key [secret] end");
        assert_eq!(r.redact("AKIAIOSFODNN7EXAMPLE").0, "[secret]");
    }

    #[test]
    fn leaves_ordinary_text_alone() {
        let r = all();
        let page = "[12] button Add to cart\nPrice: $1,299.00 · 2026-11-30 · 3 items\n## Section 4";
        assert_eq!(r.redact(page).0, page);
    }

    #[test]
    fn only_selected_kinds() {
        let r = Redactor::new(&[Pii::Card]);
        assert_eq!(r.redact("a@b.co 4242424242424242").0, "a@b.co [card ••••4242]");
    }
}
