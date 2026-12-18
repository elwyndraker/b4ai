//! `b4ai wallet ...`: managing the agent's wallets from the terminal.

use std::sync::Arc;

use anyhow::{Context, Result, bail};
use b4ai_guard::TerminalApprover;
use b4ai_wallet::{Family, Keystore, keystore, networks};
use clap::Subcommand;

use crate::BrowserArgs;

#[derive(Subcommand)]
pub enum WalletAction {
    /// Make a new wallet with a fresh key. The first of each type becomes the agent's.
    New {
        name: String,
        /// evm (Ethereum, Base…) or solana.
        #[arg(long = "type", value_name = "TYPE")]
        family: Family,
    },
    /// Import an existing key (typed without echo, or from $B4AI_WALLET_IMPORT_KEY).
    Import {
        name: String,
        #[arg(long = "type", value_name = "TYPE")]
        family: Family,
    },
    /// List wallets; * marks the ones the agent uses.
    List,
    /// Make a wallet the agent's wallet for its type.
    Use { name: String },
    /// Addresses, balances on the enabled networks, and spending limits.
    Balance,
    /// Send coins or USDC (always asks you first).
    Send {
        /// Network: base, ethereum or solana (real money).
        network: String,
        to: String,
        amount: String,
        /// "USDC", or leave out for the network's own coin (ETH, SOL).
        #[arg(long, default_value = "")]
        token: String,
    },
    /// Fetch a URL, paying with x402 if it asks (within your limits).
    Fetch {
        url: String,
        #[arg(long, default_value = "GET")]
        method: String,
        /// Refuse to pay more than this many dollars.
        #[arg(long)]
        max_usd: Option<f64>,
    },
    /// Networks the wallet knows, and which are enabled for the agent.
    Networks,
    /// Delete a wallet file. Without a backup of the key, its funds are lost.
    Remove {
        name: String,
        /// Confirm.
        #[arg(long)]
        yes: bool,
    },
}

pub async fn run(b: &BrowserArgs, action: WalletAction) -> Result<()> {
    let ks = Keystore::open()?;
    match action {
        WalletAction::New { name, family } => {
            let pass = keystore::new_passphrase()?;
            let w = ks.create(&name, family, &pass)?;
            say!("created {} wallet '{}': {}", family.name(), w.name, w.address);
            say!("the key is encrypted in {}; back up that folder and remember the passphrase", ks.dir().display());
            print_selected(&ks);
        }
        WalletAction::Import { name, family } => {
            let key = keystore::secret_input(match family {
                Family::Evm => "EVM private key (hex): ",
                Family::Solana => "Solana key (base58 or JSON array): ",
            })?;
            let pass = keystore::new_passphrase()?;
            let w = ks.import(&name, family, &key, &pass)?;
            say!("imported {} wallet '{}': {}", family.name(), w.name, w.address);
            print_selected(&ks);
        }
        WalletAction::List => {
            let sel = ks.selected();
            let list = ks.list()?;
            if list.is_empty() {
                say!("no wallets yet: `b4ai wallet new <name> --type evm` or `--type solana`");
            }
            for w in list {
                let star = [sel.evm.as_deref(), sel.solana.as_deref()].contains(&Some(w.name.as_str()));
                say!("{} {:<16} {:<7} {}", if star { "*" } else { " " }, w.name, w.family.name(), w.address);
            }
        }
        WalletAction::Use { name } => {
            let w = ks.select(&name)?;
            say!("the agent now uses '{}' for {} ({})", w.name, w.family.name(), w.address);
        }
        WalletAction::Balance => {
            let w = b.wallet(Arc::new(TerminalApprover))?.context("no wallets yet")?;
            say!("{}", w.info().await?.trim_end());
        }
        WalletAction::Send { network, to, amount, token } => {
            let w = b.wallet(Arc::new(TerminalApprover))?.context("no wallets yet")?;
            say!("{}", w.send(&network, &to, &amount, &token).await?);
        }
        WalletAction::Fetch { url, method, max_usd } => {
            let w = b.wallet(Arc::new(TerminalApprover))?.context("no wallets yet")?;
            say!("{}", w.fetch(&url, &method, None, max_usd).await?);
        }
        WalletAction::Networks => {
            let policy = b.policy()?.wallet;
            let enabled: Vec<&str> = networks::enabled(&policy).iter().map(|n| n.key).collect();
            for n in networks::all(&policy) {
                let on = enabled.contains(&n.key);
                say!("{} {:<14} {:<32} {}", if on { "*" } else { " " }, n.key, n.label, n.rpc);
            }
            say!("* = enabled for the agent ([wallet] networks in the policy file). All are mainnets: real money.");
        }
        WalletAction::Remove { name, yes } => {
            if !yes {
                bail!("this deletes the key for '{name}'; without a backup its funds are lost. Add --yes to confirm");
            }
            ks.remove(&name)?;
            say!("deleted wallet '{name}'");
        }
    }
    Ok(())
}

fn print_selected(ks: &Keystore) {
    let s = ks.selected();
    say!(
        "agent wallets: evm = {}, solana = {}",
        s.evm.as_deref().unwrap_or("none"),
        s.solana.as_deref().unwrap_or("none")
    );
}
