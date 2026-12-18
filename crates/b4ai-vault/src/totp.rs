//! One-time codes for two-step verification (TOTP, RFC 6238): the six-digit
//! codes an authenticator app shows, made from the key the site gave when
//! two-step verification was turned on.

use anyhow::{Context, Result, bail};
use data_encoding::BASE32_NOPAD;
use hmac::{Hmac, Mac};
use sha1::Sha1;
use zeroize::Zeroizing;

const STEP_SECS: u64 = 30;
const DIGITS: u32 = 6;

/// Accept a key as sites show it: base32 with spaces, dashes, lower case or
/// padding, or a whole `otpauth://totp/...?secret=...` link. Returns the key
/// as plain upper-case base32.
pub fn parse_secret(input: &str) -> Result<String> {
    let input = input.trim();
    let raw = if input.to_ascii_lowercase().starts_with("otpauth://") {
        if !input.to_ascii_lowercase().starts_with("otpauth://totp/") {
            bail!("only time-based codes (otpauth://totp/...) are supported");
        }
        for (k, v) in query(input) {
            let unsupported = match k.as_str() {
                "algorithm" => !v.eq_ignore_ascii_case("sha1"),
                "digits" => v != "6",
                "period" => v != "30",
                _ => false,
            };
            if unsupported {
                bail!("this two-step key uses {k}={v}; only the usual settings (SHA1, 6 digits, 30 s) are supported");
            }
        }
        query(input).into_iter().find(|(k, _)| k == "secret").map(|(_, v)| v).context("the link has no secret")?
    } else {
        input.to_string()
    };
    let key: String =
        raw.chars().filter(|c| !c.is_whitespace() && *c != '-' && *c != '=').collect::<String>().to_ascii_uppercase();
    let bytes = Zeroizing::new(BASE32_NOPAD.decode(key.as_bytes()).context("the two-step key is not valid base32")?);
    if bytes.len() < 10 {
        bail!("the two-step key is too short");
    }
    Ok(key)
}

/// The code for `unix_time`.
pub fn code(key: &str, unix_time: u64) -> Result<String> {
    let secret = Zeroizing::new(BASE32_NOPAD.decode(key.as_bytes()).context("the two-step key is damaged")?);
    let mut mac = Hmac::<Sha1>::new_from_slice(&secret).expect("HMAC takes any key length");
    mac.update(&(unix_time / STEP_SECS).to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = (digest[19] & 0x0f) as usize;
    let bin = u32::from_be_bytes([digest[offset] & 0x7f, digest[offset + 1], digest[offset + 2], digest[offset + 3]]);
    Ok(format!("{:0width$}", bin % 10u32.pow(DIGITS), width = DIGITS as usize))
}

/// The query of a URL as decoded (key, value) pairs, keys in lower case.
fn query(url: &str) -> Vec<(String, String)> {
    let Some((_, q)) = url.split_once('?') else { return vec![] };
    q.split('&').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (k.to_ascii_lowercase(), percent_decode(v))).collect()
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let Some(v) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 6238 test key "12345678901234567890", last six digits of its SHA1 vectors.
    const RFC_KEY: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";

    #[test]
    fn matches_the_rfc_vectors() {
        for (t, want) in [(59, "287082"), (1111111109, "081804"), (1111111111, "050471"), (1234567890, "005924")] {
            assert_eq!(code(RFC_KEY, t).unwrap(), want, "t={t}");
        }
    }

    #[test]
    fn reads_keys_as_sites_show_them() {
        assert_eq!(parse_secret("gezd gnbv gy3t qojq gezd gnbv gy3t qojq").unwrap(), RFC_KEY);
        let link = format!("otpauth://totp/Example:ada%40example.com?secret={RFC_KEY}&issuer=Example&digits=6");
        assert_eq!(parse_secret(&link).unwrap(), RFC_KEY);
        assert!(parse_secret("otpauth://hotp/x?secret=GEZDGNBVGY3TQOJQ").is_err());
        assert!(parse_secret(&format!("otpauth://totp/x?secret={RFC_KEY}&digits=8")).is_err());
        assert!(parse_secret("GEZD").is_err() && parse_secret("not base32!").is_err());
    }
}
