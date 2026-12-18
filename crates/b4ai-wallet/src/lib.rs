//! The agent's crypto wallets (EVM and Solana).
//!
//! Keys stay encrypted on disk and are only decrypted in this process; the
//! AI never sees them. Every transaction and signature is decoded into plain
//! English, simulated, checked against scam lists and shown to a person
//! before it is signed. Only small x402 payments within the user's limits go
//! through without asking.

pub mod evm;
pub mod keystore;
pub mod limits;
pub mod networks;
pub mod rpc;
pub mod scam;
mod service;
pub mod solana;
pub mod x402;

use alloy::primitives::U256;
use anyhow::{Result, bail};

pub use keystore::{Keystore, WalletFile};
pub use networks::{Family, Network};
pub use service::AgentWallet;

/// `1234500` with 6 decimals -> "1.2345".
pub fn fmt_units(v: U256, decimals: u8) -> String {
    let s = v.to_string();
    let d = decimals as usize;
    let (int, frac) = if s.len() > d {
        (s[..s.len() - d].to_string(), s[s.len() - d..].to_string())
    } else {
        ("0".into(), format!("{s:0>d$}"))
    };
    let frac = frac.trim_end_matches('0');
    if frac.is_empty() { int } else { format!("{int}.{frac}") }
}

/// "1.2345" with 6 decimals -> 1234500. Refuses more decimals than the token has.
pub fn parse_units(s: &str, decimals: u8) -> Result<U256> {
    let s = s.trim();
    let (int, frac) = s.split_once('.').unwrap_or((s, ""));
    if int.is_empty() && frac.is_empty() || !int.chars().chain(frac.chars()).all(|c| c.is_ascii_digit()) {
        bail!("'{s}' is not an amount");
    }
    if frac.len() > decimals as usize {
        bail!("'{s}' has more than {decimals} decimal places");
    }
    let digits = format!("{}{frac:0<width$}", if int.is_empty() { "0" } else { int }, width = decimals as usize);
    U256::from_str_radix(&digits, 10).map_err(|_| anyhow::anyhow!("'{s}' is too large"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units() {
        assert_eq!(fmt_units(U256::from(1_234_500u64), 6), "1.2345");
        assert_eq!(fmt_units(U256::from(5u64), 6), "0.000005");
        assert_eq!(fmt_units(U256::from(2_000_000u64), 6), "2");
        assert_eq!(parse_units("1.2345", 6).unwrap(), U256::from(1_234_500u64));
        assert_eq!(parse_units(".5", 9).unwrap(), U256::from(500_000_000u64));
        assert!(parse_units("1.0000001", 6).is_err());
        assert!(parse_units("-1", 6).is_err());
        assert!(parse_units("1e5", 6).is_err());
    }
}
