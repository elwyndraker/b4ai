---
title: Wallets and payments
description: EVM and Solana wallets, x402 payments, spending limits and web3 apps.
---

:::caution[Real money]
The wallet works on mainnets only, so every payment spends real money. It has not had an outside security audit yet. Read this page before you fund a wallet, and keep only small amounts in it.
:::

The agent can hold **EVM** (Ethereum, Base…) and **Solana** wallets. You choose which wallet it uses for each.

## Wallets

```sh
b4ai wallet new my-evm --type evm          # or: b4ai wallet import my-evm --type evm
b4ai wallet new my-sol --type solana
b4ai wallet list                           # * marks the agent's wallets
b4ai wallet use my-evm                     # switch the agent's EVM wallet
b4ai wallet balance                        # addresses, balances, limits
b4ai wallet networks                       # which networks are enabled
b4ai wallet send base 0xRecipient 1.5 --token USDC
b4ai wallet fetch https://api.example/paid --max-usd 0.05
b4ai wallet remove my-sol --yes            # without a backup of the key, its funds are lost
```

## Keys

- Keys are encrypted with your passphrase (Argon2id and XChaCha20-Poly1305) in `~/.local/share/b4ai/wallets`.
- The AI never sees them, and there is no command to export them.
- Give the passphrase through `B4AI_WALLET_PASSPHRASE`, or type it once per run.
- **Back up that folder and remember the passphrase.** Without both, the funds are gone.

## Networks

- **Mainnets only:** Base, Ethereum and Solana. There is no test-network mode.
- **Enabled by default:** Base and Solana, which have low fees.
- **Ethereum** needs adding to `[wallet] networks` in the [policy file](/policy/).

## Spending limits

| Setting | Default | Meaning |
|---|---|---|
| `auto_pay_up_to_usd` | $0 | x402 payments in USDC up to this amount go through without asking. $0 means every payment asks |
| `max_payment_usd` | $1 | Larger payments are refused, even with approval |
| `daily_limit_usd` | $5 | All payments in a day |
| `site_daily_limit_usd` | $2 | Payments to one site in a day |

By default **a person approves every payment, signature and transfer**. `--approve-all` does not apply to the wallet. The limits currently cover USDC. ETH and SOL transfers always ask.

Starting in 0.1.5, sessions sharing a wallet directory reserve USDC against the same limits before signing. Restart all older sessions after upgrading. A known failure before submission releases the reservation. A submitted transfer with an uncertain outcome or a signed x402 authorization counts until midnight UTC. Check the outcome before retrying.

If b4AI cannot verify the spending history, it refuses new USDC payments. Preserve both `spending.json` and `spending.lock` when moving or restoring the wallet directory.

## Before anything is signed

1. **Explained.** The transaction is decoded into plain English. Unlimited token approvals, "control of all your NFTs", Solana authority changes and Permit/Permit2 signatures are flagged.
2. **Simulated.** It is run on the network first to show what would leave and enter the wallet. A transaction that would fail is refused.
3. **Checked.** Sites and addresses are checked against public scam lists from MetaMask, ScamSniffer and Phantom, downloaded daily.
4. **Sign-in messages** (Sign-In with Ethereum or Solana) for a different site than the page asking are refused as phishing.

## x402 payments

x402 lets a website or API ask for a small payment with an HTTP `402 Payment Required` response.

- **Paid APIs:** use `b4ai wallet fetch` or the `wallet_fetch` tool.
- **Paid pages:** the browser notices the 402, pays within your limits (or asks), and loads the page again.
- **Versions:** x402 v1 (`X-PAYMENT`) and v2 (`PAYMENT-SIGNATURE`), on EVM (EIP-3009) and Solana (SPL `TransferChecked`).

## Web3 apps

Pages can find an "Agent Wallet" through `window.ethereum` (EIP-1193), EIP-6963 discovery and the Solana Wallet Standard. Only the top page gets it, never embedded frames. A person approves every connection, transaction and signature. Blind signing (`eth_sign`) is refused. Turn it all off with `dapps = false` or `--no-wallet`.

## What has been tested

- Balance reads and the built-in USDC addresses were checked on the live networks.
- A real x402 server accepted b4AI's payment format and signature, and refused only because the wallet had no funds.
- No funded payment or transfer has gone through yet. The code paths are covered by in-process tests against mock nodes that check every signature.
