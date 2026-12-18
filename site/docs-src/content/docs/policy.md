---
title: Policy file
description: All safety settings in one file.
---

```sh
b4ai policy init     # writes ~/.config/b4ai/policy.toml, with comments
b4ai policy          # shows what is in effect
```

Options on the command line, such as `--allow-domain`, are added on top of the file. Use `--policy FILE` to pick a different file.

## The default file

```toml
[approval]
# Actions that need a person's approval:
#   payment   paying, buying, ordering, donating, transferring money
#   send      sending messages, posting, publishing as the user
#   delete    deleting, removing, cancelling, closing accounts
#   login     submitting a login form
#   password  typing into a password field
#   new_site  opening a site not visited before in this session
ask = ["payment", "send", "delete", "login", "password", "upload"]
# When no one can be asked: "deny" (safe) or "allow".
when_unavailable = "deny"

[domains]
# If not empty, the agent may only open these sites and their subdomains.
allow = []
# The agent may never open these sites or their subdomains.
block = []

[privacy]
# Removed from pages before the AI sees them:
#   card, iban, ssn, secret (API keys, private keys, tokens), email, phone
redact = ["card", "iban", "ssn", "secret"]
# Mark page text that looks like instructions aimed at an AI.
injection_warnings = true

[log]
# An encrypted record of what the agent did, kept only on this computer.
# It never contains page content or what was typed.
enabled = true
keep_days = 30

[logins]
# Saved logins (`b4ai logins add`) the agent may use, by site: b4AI types
# the password itself and the AI never sees it. "*" = every saved login,
# [] = none, or a list such as ["github.com", "shop.example"]. Each login
# is still shown to a person first while "login" is in [approval] ask.
allow = ["*"]

[wallet]
# Networks the agent may use: base, ethereum, solana. These are mainnets:
# every payment spends real money.
networks = ["base", "solana"]
# x402 payments in USDC up to this many dollars go through without asking.
# 0 = a person approves every payment.
auto_pay_up_to_usd = 0.0
# Hard limits for USDC payments: more is refused, even with approval.
max_payment_usd = 1.0
daily_limit_usd = 5.0
site_daily_limit_usd = 2.0
# Let web3 sites ask to use the wallet. A person approves every
# connection and every signature.
dapps = true
# Your own RPC endpoints, if you don't want the public ones:
# rpc = { base = "https://...", solana = "https://..." }
```
