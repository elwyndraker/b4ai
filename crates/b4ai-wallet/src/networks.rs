//! Networks the agent's wallets can use. Mainnets only: every network here
//! moves real money.

use anyhow::{Result, bail};
use b4ai_guard::WalletPolicy;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Family {
    Evm,
    Solana,
}

impl Family {
    pub fn name(self) -> &'static str {
        match self {
            Family::Evm => "evm",
            Family::Solana => "solana",
        }
    }
}

impl std::str::FromStr for Family {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        match s.to_ascii_lowercase().as_str() {
            "evm" | "eth" | "ethereum" => Ok(Family::Evm),
            "solana" | "sol" => Ok(Family::Solana),
            other => bail!("unknown wallet type '{other}' (use evm or solana)"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Network {
    /// Our name, also the x402 v1 network name: "base".
    pub key: &'static str,
    pub label: &'static str,
    pub family: Family,
    /// EVM chain id (0 for Solana).
    pub chain_id: u64,
    /// CAIP-2 id, used by x402 v2: "eip155:8453", "solana:5eyk…".
    pub caip2: &'static str,
    /// Wallet Standard chain id for Solana apps: "solana:mainnet".
    pub standard_chain: &'static str,
    pub rpc: String,
    pub native: &'static str,
    pub native_decimals: u8,
    /// USDC contract (EVM) or mint (Solana).
    pub usdc: &'static str,
    pub explorer_tx: &'static str,
}

impl Network {
    pub fn tx_link(&self, tx: &str) -> String {
        format!("{}{tx}", self.explorer_tx)
    }
}

pub const USDC_DECIMALS: u8 = 6;

fn builtin() -> Vec<Network> {
    vec![
        Network {
            key: "base",
            label: "Base",
            family: Family::Evm,
            chain_id: 8453,
            caip2: "eip155:8453",
            standard_chain: "",
            rpc: "https://mainnet.base.org".into(),
            native: "ETH",
            native_decimals: 18,
            usdc: "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913",
            explorer_tx: "https://basescan.org/tx/",
        },
        Network {
            key: "ethereum",
            label: "Ethereum",
            family: Family::Evm,
            chain_id: 1,
            caip2: "eip155:1",
            standard_chain: "",
            rpc: "https://ethereum-rpc.publicnode.com".into(),
            native: "ETH",
            native_decimals: 18,
            usdc: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
            explorer_tx: "https://etherscan.io/tx/",
        },
        Network {
            key: "solana",
            label: "Solana",
            family: Family::Solana,
            chain_id: 0,
            caip2: "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp",
            standard_chain: "solana:mainnet",
            rpc: "https://api.mainnet-beta.solana.com".into(),
            native: "SOL",
            native_decimals: 9,
            usdc: "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
            explorer_tx: "https://explorer.solana.com/tx/",
        },
    ]
}

/// Every network we know, with RPC overrides from the policy applied.
pub fn all(policy: &WalletPolicy) -> Vec<Network> {
    let mut nets = builtin();
    for n in &mut nets {
        if let Some(url) = policy.rpc.get(n.key) {
            n.rpc = url.clone();
        }
        if let Some(url) = std::env::var_os(format!("B4AI_RPC_{}", n.key.replace('-', "_").to_uppercase())) {
            n.rpc = url.to_string_lossy().into_owned();
        }
    }
    nets
}

/// The networks the agent is allowed to use.
pub fn enabled(policy: &WalletPolicy) -> Vec<Network> {
    all(policy).into_iter().filter(|n| policy.networks.iter().any(|k| k == n.key)).collect()
}

/// Find an enabled network by our name, x402 v1 name, CAIP-2 id or EVM chain id.
pub fn find(policy: &WalletPolicy, name: &str) -> Result<Network> {
    let all = all(policy);
    let Some(n) = all.iter().find(|n| {
        n.key == name
            || n.caip2 == name
            || (!n.standard_chain.is_empty() && n.standard_chain == name)
            || (n.chain_id != 0 && name == format!("eip155:{}", n.chain_id))
    }) else {
        bail!("unknown network '{name}'");
    };
    if !policy.networks.iter().any(|k| k == n.key) {
        bail!("the network {} is not enabled for the agent (add it to [wallet] networks)", n.key);
    }
    Ok(n.clone())
}

pub fn by_chain_id(policy: &WalletPolicy, chain_id: u64) -> Result<Network> {
    find(policy, &format!("eip155:{chain_id}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_mainnets_exist() {
        let p = WalletPolicy::default();
        let keys: Vec<_> = all(&p).iter().map(|n| n.key).collect();
        assert_eq!(keys, ["base", "ethereum", "solana"]);
        assert_eq!(enabled(&p).iter().map(|n| n.key).collect::<Vec<_>>(), ["base", "solana"]);
    }

    #[test]
    fn find_by_any_name() {
        let mut p = WalletPolicy::default();
        assert_eq!(find(&p, "eip155:8453").unwrap().key, "base");
        assert_eq!(find(&p, "solana:mainnet").unwrap().key, "solana");
        assert!(find(&p, "ethereum").unwrap_err().to_string().contains("not enabled"));
        p.networks.push("ethereum".into());
        assert_eq!(by_chain_id(&p, 1).unwrap().key, "ethereum");
        assert!(find(&p, "").is_err(), "an empty name is not Base");
        for gone in ["base-sepolia", "sepolia", "solana-devnet", "eip155:84532", "solana:devnet"] {
            assert!(find(&p, gone).unwrap_err().to_string().contains("unknown network"), "{gone}");
        }
    }
}
