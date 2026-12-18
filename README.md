# b4AI: Browser for AI

**A headless browser built for AI agents.** Pages come back as compact text with numbered elements, only the changes
come back after each action, and a person approves anything sensitive.

[Website](https://b4ai.xyz) · [Docs](https://docs.b4ai.xyz) · [Install](#install) · [Security](SECURITY.md) ·
[License](#license)

```
url: https://github.com/login
title: Sign in to GitHub · GitHub

# Sign in to GitHub
[2] input:text Username or email address
[3] input:password Password
[4] Forgot password?
[5] button Sign in
```

That page costs an agent **158 tokens**, against **19,499** as raw HTML and **630** with Playwright MCP. The agent
acts by number (`click 5`), and after each action it gets back only what changed:

```
clicked [1]
changes on this page:
- [1] button Add to cart
+ [1] button Added ✓
- Cart: 0 items
+ Cart: 1 items
```

> **Status: early.** b4AI works and is tested on Linux, but there is no packaged release yet: for now you build it
> from source (below). Prebuilt packages for `pip` and `npm` come with the first release.

## Why

Across 10 real sites, against the real Playwright MCP ([details](bench/results-2026-11-30-phase1.md)):

| | total tokens | compared with Playwright MCP |
|---|---:|---:|
| raw HTML | 2,126,005 | |
| Playwright MCP | 213,802 | 1x |
| b4AI `full` | 41,076 | 5.2x fewer |
| b4AI `act` | 14,848 | 14.4x fewer (median per page: about 7x) |

## Features

**Seeing pages**
- Four snapshot modes: `full` (text and elements), `act` (headings and controls only, the cheapest), `read` (main
  content as plain text) and `extract` (tables, repeated items and schema.org data, as JSON).
- Element numbers stay the same while an element is on the page, even when a framework re-renders it.
- Reliable "page is ready" detection from network activity and DOM changes, across frames.
- Embedded frames from other sites (payment forms, sign-in widgets) appear inside the snapshot; popups become tabs.

**Acting**
- Navigate, click, type, choose from dropdowns, upload files, press keys, scroll, go back and forward, take screenshots.

**Privacy and safety**
- **Approval before sensitive actions:** paying, sending, deleting, logging in, typing passwords and uploading are
  shown to a person first. If nobody can be asked, the action is refused.
- **Site rules:** allow or block domains, enforced both before the agent acts and inside the browser's network layer.
- **Personal data hidden from the AI:** card numbers, IBANs, US social security numbers, API keys and private keys.
- **Prompt-injection defences:** text a human can't see is removed, instruction-like page text is flagged, and page
  content is wrapped in tags the page can't break out of.
- **Ads, trackers and cookie banners:** blocked with Brave's adblock engine; cookie banners are answered with *reject*.
- **Nothing sent home:** no telemetry. The only connections b4AI makes on its own are downloads of public filter and
  scam lists.
- **Fresh profile every run**, and an encrypted activity log on your own computer.

**Crypto wallets (optional)**
- EVM (Ethereum, Base) and Solana wallets the agent can use, with x402 payments for paid pages and APIs.
- **Mainnet only, so it spends real money.** A person approves every signature and transfer by default, hard limits
  apply ($1 a payment, $5 a day by default), and every transaction is decoded, simulated and checked against scam
  lists first. See [wallets and payments](https://docs.b4ai.xyz/wallet/).

## Install

b4AI is built for Linux, macOS and Windows (so far tested on Linux). You need two things: **Rust**, to build it, and a **Chromium-family browser**,
which `b4ai setup` downloads for you if you don't have one.

### 1. Install Rust (skip if `cargo --version` already works)

On Linux or macOS:

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

Then open a new terminal. On Windows, download and run `rustup-init.exe` from [rustup.rs](https://rustup.rs), which
also offers to install the C++ build tools Rust needs.

Building also needs a C compiler. Most systems have one. If the build complains that it can't find one:

| System | Install |
|---|---|
| Debian, Ubuntu | `sudo apt install build-essential` |
| Fedora | `sudo dnf install gcc` |
| macOS | `xcode-select --install` |
| Windows | Visual Studio Build Tools ("Desktop development with C++"), offered by `rustup-init.exe` |

### 2. Install b4AI

```sh
cargo install --locked --git https://github.com/elwyndraker/b4ai b4ai-cli
```

This builds the `b4ai` program and puts it on your PATH (in `~/.cargo/bin`). The first build takes a few minutes.

### 3. Set it up

```sh
b4ai setup
```

`b4ai setup` is safe to run again. It:
1. **Gets a browser:** uses a Chromium-family browser you already have, or downloads Google's headless Chrome
   (about 130 MB) into `~/.cache/b4ai/browsers`.
2. **Sets up approvals:** a desktop pop-up (macOS dialog, or zenity/kdialog on Linux) that asks you before payments,
   sending, deleting and logging in.
3. **Connects your AI apps:** Claude Code, Claude Desktop, Cursor, VS Code, Windsurf, Gemini CLI and Codex. Existing
   settings are kept, with a `.bak` copy of each file it changes.

Use `b4ai setup --dry-run` to see what it would change, or `b4ai setup cursor claude-code` to set up only those apps.
Restart your AI apps afterwards.

### 4. Try it

Ask your AI app: *"Open news.ycombinator.com and tell me the top three stories."* Or from the terminal:

```sh
b4ai open github.com/login               # print a page as an agent sees it
b4ai open en.wikipedia.org --mode read   # main text only
b4ai repl example.com                    # browse by hand; type `help`
```

### Update or remove

```sh
cargo install --locked --git https://github.com/elwyndraker/b4ai b4ai-cli --force   # update
cargo uninstall b4ai-cli                                                         # remove
```

## Use it

### In an AI app (MCP)

`b4ai setup` connects your apps for you. To add b4AI by hand, run the command `b4ai` with the argument `mcp`. For
example, in Claude Code:

```sh
claude mcp add b4ai -- b4ai mcp
```

Tools: `browser_navigate`, `browser_snapshot`, `browser_extract`, `browser_click`, `browser_type`, `browser_select`,
`browser_upload`, `browser_press`, `browser_scroll`, `browser_back`, `browser_tab`, `browser_screenshot`,
`browser_console`, `browser_requests`, `wallet_info`, `wallet_send`, `wallet_fetch`.
See [Connect an AI app](https://docs.b4ai.xyz/mcp/).

### In your own agent (Python and TypeScript SDKs)

```sh
pip install "b4ai @ git+https://github.com/elwyndraker/b4ai#subdirectory=sdk/python"
```

```python
from b4ai import Browser

with Browser() as browser:
    print(browser.goto("news.ycombinator.com"))  # the page, with numbered elements
    print(browser.click(3))                      # only what changed
```

The TypeScript SDK is in [`sdk/typescript`](sdk/typescript/README.md). Both SDKs come with four example Claude agents:
shopping, research, form filling and web-app testing. Docs: [Python](https://docs.b4ai.xyz/python/),
[TypeScript](https://docs.b4ai.xyz/typescript/).

### Rules for the agent

```sh
b4ai policy init     # writes ~/.config/b4ai/policy.toml, with comments
b4ai policy          # shows what is in effect
```

The policy file sets what needs approval, which sites are allowed or blocked, what personal data is hidden and how
long the activity log is kept. See the [policy file](https://docs.b4ai.xyz/policy/) and the
[security model](https://docs.b4ai.xyz/security-model/), which also lists the known limits.

### Testing your own web app

On local addresses (localhost, 127.0.0.1, private networks) b4AI also records console messages, uncaught errors and
failed requests, and tells the agent when something went wrong. See
[testing your web app](https://docs.b4ai.xyz/dev-mode/).

## Documentation

Everything is at **[docs.b4ai.xyz](https://docs.b4ai.xyz)**: quickstart, concepts, commands, policy file, SDKs,
security model, wallets and FAQ.

## Development

```sh
git clone https://github.com/elwyndraker/b4ai
cd b4ai
cargo build --release                                    # the program: target/release/b4ai
cargo test                                               # unit tests and end-to-end tests in a real headless Chromium
cd sdk/python && python -m unittest discover -s tests    # Python SDK
cd sdk/typescript && npm install && npm test             # TypeScript SDK
```

| Path | What |
|---|---|
| `crates/b4ai-cli` | The `b4ai` program: `setup`, `open`, `repl`, `mcp`, `bench`, `policy`, `log`, `wallet` |
| `crates/b4ai-core` | Engine-independent agent layer: snapshots, actions, diffs, the `Backend` trait |
| `crates/b4ai-chromium` | Chromium backend: tabs, frames, blocking, cookie banners; `agent.js` builds snapshots in the page |
| `crates/b4ai-cdp` | Minimal Chrome DevTools Protocol client and browser launcher |
| `crates/b4ai-guard` | Safety layer: policy, approvals, site rules, personal-data hiding, injection warnings, activity log |
| `crates/b4ai-blocklist` | Ad, tracker and annoyance blocking |
| `crates/b4ai-wallet` | EVM and Solana wallets: keystore, transfers, x402, decoding and simulation, scam lists |
| `sdk/python`, `sdk/typescript` | SDKs and example agents |
| `site` | The website and docs |
| `bench` | Token and speed benchmarks |
| `tests/fixtures` | Pages the browser tests run against |

See [CONTRIBUTING.md](CONTRIBUTING.md) before opening a pull request.

## Security

Please report security problems privately to **security@b4ai.xyz**, not in public issues. See [SECURITY.md](SECURITY.md).

## License

b4AI is licensed under the [Apache License, Version 2.0](LICENSE). See [NOTICE](NOTICE) for attributions.

Unless you say otherwise, any contribution you submit for inclusion in b4AI is licensed under the same terms, with no
additional conditions.
