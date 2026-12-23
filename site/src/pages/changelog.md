---
layout: ../layouts/Prose.astro
title: Changelog
label: changelog
description: What changed in b4AI, newest first.
lede: What changed, newest first.
---

## Next: 0.2.0, repeat tasks, sessions and a built-in agent

Not released yet. The code is on [GitHub](https://github.com/elwyndraker/b4ai).

- **Repeat a task without an AI.** Save the steps of a session, then run them again with `b4ai run my-task`, with no tokens spent. Passwords and card numbers are never saved.
- **Separate sessions for several agents.** `b4ai mcp --port 8080` gives each one its own cookies, tabs and approvals in one shared browser. Four sessions took 513 MB, against about 745 MB for four separate browsers.
- **A built-in agent.** `b4ai agent "your task"` does a task from the terminal with Claude, using the same approvals. It needs Claude API access.
- **Puppeteer and Playwright** scripts can connect to `b4ai serve`. Ads and blocked sites stay blocked, but approvals don't apply there.
- **Batches and waits.** An agent can do up to 10 steps in one call, and wait for an element, a text or an address.
- **Less waiting** on pages that keep sending tracking reports.

See [scripts and the built-in agent](https://docs.b4ai.xyz/automation/).

## 2026-12-22: 0.1.5, browser recovery and shared spending limits

- **Recover after a crash.** b4AI refreshes tabs and frames after missed events. If Chrome exits, b4AI starts a fresh browser or reconnects to the configured endpoint. Take a [full snapshot](https://docs.b4ai.xyz/mcp/#recover-after-a-browser-interruption) before continuing. b4AI never replays an interrupted action. Check whether a payment or submission went through before trying again.
- **Share USDC limits across sessions.** Sessions using the same wallet directory reserve funds against the daily allowance before signing. Uncertain sends count until midnight UTC. b4AI refuses new USDC payments if it cannot verify spending history. [Restart all older wallet sessions after upgrading](https://docs.b4ai.xyz/wallet/#spending-limits).
- **Diagnose setup problems.** Run `b4ai doctor` to check Chrome, MCP settings, policy and cached filters.
- **Keep approvals responsive.** Browser work queues have limits, and time spent in Python and TypeScript approval callbacks no longer counts against the action timeout. b4AI also warns when a page is still loading or a snapshot is incomplete.
- **Upgrade from a pinned version.** Run `uv tool install b4ai@latest` and restart your AI app. From 0.1.5 onward, uv tool users can also run `b4ai update`. See the [upgrade guide](https://docs.b4ai.xyz/upgrade/).

## 2026-12-19: 0.1.4, signed agent identity

- **Sites can check that a visit comes from your agent.** `b4ai identity init https://bots.example.com` makes a key, and b4AI then signs every request with it (Web Bot Auth, the format Cloudflare verifies). Sites that allow verified agents can let yours in instead of blocking an unknown bot.
- The identity is yours: you publish the public key on your own domain (`b4ai identity directory` writes the files) and register it with Cloudflare. The private key stays in your system's keychain, and the AI never sees it.
- `b4ai identity check` asks Cloudflare whether it recognises the signature. `--no-identity` turns signing off for one run. See [agent identity](https://docs.b4ai.xyz/identity/#a-signed-identity-for-your-agent).
- **b4AI tells you when an update is out.** After a command, your terminal shows one line with the update command. In an AI app, the AI is told once so it can pass it on. b4AI checks PyPI at most once a day; turn it off with `B4AI_NO_UPDATE_CHECK=1`.

## 2026-12-18: 0.1.3, saved logins

- **Your agent can log in without seeing your passwords.** Save a login once with `b4ai logins add github.com`. When the agent is on the sign-in page and calls `browser_login`, b4AI asks you, then types the username, password and one-time code itself. The agent only learns whether it worked.
- Logins are encrypted, with the key in your system's keychain (macOS Keychain, Windows Credential Manager, Linux Secret Service), or a passphrase where there is none.
- A saved login is only filled into the site it was saved for, over https.
- Sign-ins over several pages (email, then password, then a code) work too. Add `--code` to save the two-step key, and b4AI makes the six-digit codes.
- Choose which saved logins each agent may use: `[logins] allow` in the policy file, or `--use-login github.com`.
- In the SDKs: `login()`. In `b4ai repl`: `login`. See [saved logins](https://docs.b4ai.xyz/identity/).

## 2026-12-18: 0.1.2, `b4ai setup` works again

- **Fix:** `b4ai setup` stopped with "the browser started but could not show a page" even when the browser worked. Its check still looked for the old lowercase name. Run `uv tool install b4ai@latest`, then `b4ai setup`.

## 2026-12-18: 0.1.1, screenshots at any screen size

- **See a page the way a phone, tablet or desktop shows it.** `browser_screenshot` takes a `device` (`phone`, `tablet`, `desktop`) or any `width`, then puts the page back to its normal size.
- **Full-page screenshots**: `full_page` returns the whole page, top to bottom, as several screen-sized pictures (4 at most by default, up to 10), so each one stays sharp enough to read. Pages that load images as you scroll get them loaded first.
- If a page is wider than the screen (a common phone bug), the screenshot says so.
- Text snapshots are still how agents read pages and act. Screenshots are for checking how something looks.
- In the SDKs: `screenshot(device=..., width=...)` and `full_page_screenshots()` (Python), `screenshot({ device, width })` and `fullPageScreenshots()` (TypeScript).

## 2026-12-18: 0.1.0, first release

- b4AI is out: `pip install b4ai` on Linux, macOS and Windows, or download the program from GitHub.

## 2026-12-16: New name, b4AI

- The product is now **b4AI**, short for "Browser for AI". The command is `b4ai`, the SDKs are `b4ai` on PyPI and npm, and settings live in `~/.config/b4ai`. It was called `ab` while it was being built.

## 2026-12-16: Upload, extract, other languages, mainnet-only wallet

- **File upload**, on the field itself or the styled button beside a hidden one. A person approves every upload; key, password and token files are always refused.
- **`extract` mode**: tables, repeated items (products, search results) and schema.org data, as JSON.
- **Sensitive buttons in about 20 more languages** ("Payer", "Jetzt bezahlen", "立即购买", "결제하기"…).
- **Prompt-injection test set**: 140 planted instructions and 182 ordinary lines. The detector flags 98% with no false alarms; on fresh text it had not seen, it caught about 87%.
- **Faster "page is ready"** once a page has fully loaded: simple pages now take about 0.3 s instead of 0.5–0.6 s.
- **The wallet works on mainnets only** (Base, Ethereum, Solana). Test networks were removed. New, stricter defaults: a person approves every payment, at most $1 a payment, $2 a site a day and $5 a day.

## 2026-12-04: Website and docs

- First version of this website, the documentation, and the legal pages.

## 2026-12-03: SDKs and one-command setup

- **Python and TypeScript SDKs**, tested against the real browser. They hand Claude (or an OpenAI-format model) b4AI's tools and instructions directly.
- **`b4ai setup`** finds or downloads a browser, sets up approval pop-ups, and connects b4AI to Claude Code, Claude Desktop, Cursor, VS Code, Windsurf, Gemini CLI and Codex.
- **Example agents** in both languages: shopping, research, form filling, web-app testing.
- **Testing your own web app:** on local addresses, b4AI records console errors and failed requests and tells the agent.
- **Faster "page is ready":** 34% faster across the benchmark sites. Images, fonts, beacons and prefetches no longer hold a page up.
- First benchmark against Obscura, a lighter browser engine.

## 2026-11-30 to 2026-12-02: Core browser, safety layer, wallets

**Core browser**
- Pages as short text with numbered elements, in `full`, `act` and `read` modes.
- Element numbers stay the same when the page redraws. Only changes come back after each action.
- Embedded frames from other sites, pop-ups as tabs, ad and tracker blocking, cookie banners rejected.
- MCP server and command-line tool.
- 14.4x fewer tokens than Playwright MCP in `act` mode, 5.2x fewer in `full` mode, across ten sites.

**Safety layer**
- Approval before paying, sending, deleting, logging in and typing passwords.
- Site rules enforced before acting and inside the browser.
- Personal data hidden from the AI. Prompt-injection warnings. An encrypted local activity log. The `b4ai policy` settings file.

**Wallets (first version)**
- EVM and Solana wallets on mainnet, a person approves every payment, hard spending limits.
- x402 payments for paid APIs and pages.
- Plain-English transaction summaries, simulation before signing, and scam-list checks.
- A wallet for web3 sites, with a person approving every connection and signature.
