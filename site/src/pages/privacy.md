---
layout: ../layouts/Legal.astro
title: Privacy Policy
description: What b4AI and this website collect. In short, almost nothing.
updated: '2026-12-19'
draft: false
---


**In short:** the b4AI software sends us nothing. This website has no trackers, no cookies and no analytics. The b4AI cloud doesn't exist yet. When it does, this policy will be updated before it opens.

b4AI is responsible for this policy ("we", "us").

## 1. The b4AI software

b4AI runs on your computer. **It sends no information to us**: no telemetry, no usage statistics, no crash reports, no record of the pages you visit.

### What b4AI keeps on your computer

| What | Where | Details |
|---|---|---|
| Activity log | `~/.local/share/b4ai/audit` | Encrypted. Records what the agent did, on which site, and whether you approved it. Never holds page content or anything typed. Deleted after 30 days by default; `b4ai log wipe` deletes it all; `--no-log` turns it off. |
| Log key | `~/.config/b4ai/audit.key` | Readable only by you |
| Wallets | `~/.local/share/b4ai/wallets` | Keys encrypted with your passphrase |
| Spending record | `~/.local/share/b4ai/wallets/spending.json` | Today's wallet spending, used to enforce your daily limits |
| Browser profile | Temporary | Deleted after each run, unless you choose a folder with `--profile` |
| Cached lists and browsers | `~/.cache/b4ai` | Public filter lists, scam lists and a downloaded browser |

We can't see any of this.

### What b4AI downloads, and who sees the request

To work, b4AI fetches some public files. The services that host them see your IP address and the time of the request, as with any download:

- **Ad and tracker filter lists** (EasyList, EasyPrivacy, Fanboy), about every 4 days. Turn off with `--no-block`.
- **Wallet scam lists** (MetaMask, ScamSniffer, Phantom), at most daily, only if you have made a wallet.
- **Blockchain network data** from public RPC endpoints, when the wallet checks balances, simulates or sends transactions. You can use your own endpoints instead.
- **A browser** (Google's headless Chrome), once, if you have none and ask b4AI to download one.
- **The newest version number** from PyPI (pypi.org, where b4AI is published), at most once a day, so b4AI can tell you when an update is out. The request carries b4AI's version and nothing else. Turn off with `B4AI_NO_UPDATE_CHECK=1`.

### Websites your agent visits

When your agent opens a website, that website sees the visit like any other browser visit, and its own privacy policy applies. b4AI blocks common trackers and rejects optional cookies by default, but it can't control what a website collects.

### AI providers

b4AI gives page text to the AI app or model you connect it to. That provider's privacy policy covers what happens next. b4AI hides some personal data (card numbers, bank numbers, social security numbers, secrets, and optionally emails and phone numbers) before the page reaches the AI, but it cannot catch everything.

## 2. This website

- No analytics, no tracking pixels, no cookies, no fingerprinting.
- Your light or dark theme choice is saved in your browser's local storage. It never leaves your device.
- The site and the docs are served by Cloudflare. Like any web host, Cloudflare processes your IP address and basic request details to deliver pages and protect against attacks. See [Cloudflare's privacy policy](https://www.cloudflare.com/privacypolicy/).
- If we ever add visitor counts, they will be cookie-free and anonymous, and this policy will say so first.

## 3. When you contact us

If you email us, for example to report a security problem, we keep your email and message to reply, and delete them within 12 months of our last message, unless the law requires us to keep them longer.

## 4. The b4AI cloud (later)

The hosted version will need to process some data: account details, billing, and the browser sessions you run. Before it opens, this section will set out exactly what is collected, why, where it is stored, for how long, and who processes it.

## 5. Your rights

Depending on where you live (for example under the GDPR in Europe or the CCPA in California), you may have the right to access, correct, delete or export personal data we hold about you, and to complain to a data protection authority. Since the software sends us nothing, we usually hold no data about you at all. To ask, email [hello@b4ai.xyz](mailto:hello@b4ai.xyz).

## 6. Children

b4AI and this website are not meant for children under 16.

## 7. Changes

If this policy changes, we'll update the date at the top and note important changes in the [changelog](/changelog/).

## 8. Contact

b4AI: [hello@b4ai.xyz](mailto:hello@b4ai.xyz)
