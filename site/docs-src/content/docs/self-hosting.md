---
title: Self-hosting
description: Run b4AI on your own machines, servers and browsers.
---

b4AI is self-hosted by design. The open-source version runs entirely on your computer or your server, and needs no account.

## What b4AI connects to on its own

- **Filter lists** for ad and tracker blocking (EasyList, EasyPrivacy, Fanboy's cookie list), downloaded every 4 days and cached in `~/.cache/b4ai`. Turn this off with `--no-block`.
- **Scam lists** for the wallet (MetaMask, ScamSniffer, Phantom), downloaded at most daily, and only if you have made a wallet. Turn the wallet off with `--no-wallet`.
- **The networks' public RPC endpoints**, for balances, simulation and payments, only when the wallet is used. You can set your own in the policy file.
- **A browser download**, once, if `b4ai setup` or `b4ai install-browser` finds no browser.
- **PyPI**, at most once a day, for the newest version number, so b4AI can tell you when an update is out. The request carries nothing but b4AI's version. Turn it off with `B4AI_NO_UPDATE_CHECK=1`; it is also off when `CI` is set, and in the Python and TypeScript SDKs.
- **The Claude API**, only if you use `b4ai agent` (0.2.0+). It receives your task and the pages the agent reads.

Apart from that, nothing about you or the pages you visit is sent anywhere. There is no telemetry.

## On a server

```sh
b4ai install-browser                                  # or point to one: --chrome /path, or $B4AI_CHROME
b4ai mcp --allow-domain example.com --approve-cmd ./ask-slack.sh
```

On a server, nobody is at the screen to approve. Use `--approve-cmd` with a script that asks someone (a chat message, a push notification), or narrow what the agent can do with site rules. If nobody can be asked, sensitive actions are refused.

## Use a browser you already run

```sh
b4ai mcp --connect ws://127.0.0.1:9222/devtools/browser/<id>
```

b4AI drives any Chromium-family browser over the Chrome DevTools Protocol.

## Where things are stored

| Folder | Holds | Change with |
|---|---|---|
| `~/.config/b4ai` | Policy file, log key | `B4AI_CONFIG_DIR` |
| `~/.local/share/b4ai` | Wallets, activity log, saved scripts (0.2.0+) | `B4AI_DATA_DIR` |
| `~/.cache/b4ai` | Filter lists, scam lists, downloaded browsers | `B4AI_CACHE_DIR` |
