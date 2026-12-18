---
layout: ../layouts/Prose.astro
title: Changelog
label: changelog
description: What changed in b4AI, newest first.
lede: What changed, newest first. b4AI has not had its first public release yet.
---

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

- First version of this website, the documentation, and draft legal pages.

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
