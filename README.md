<p align="center">
  <a href="https://b4ai.xyz"><picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/logo-dark.svg">
    <img src=".github/assets/logo-light.svg" alt="b4AI logo" height="170">
  </picture></a>
</p>
<h1 align="center">b4AI: Browser for AI</h1>
<p align="center">
<strong>A headless browser built for AI agents.</strong><br>
Pages as compact text. Only what changed after each action.<br>
A person approves anything sensitive.
</p>

<div align="center">

[![License](https://img.shields.io/github/license/elwyndraker/b4ai)](LICENSE)
[![PyPI](https://img.shields.io/pypi/v/b4ai)](https://pypi.org/project/b4ai/)
[![CI](https://img.shields.io/github/actions/workflow/status/elwyndraker/b4ai/ci.yml?branch=main&label=CI)](https://github.com/elwyndraker/b4ai/actions/workflows/ci.yml)
[![Follow on X](https://img.shields.io/badge/follow-%40heil__kaizen-000000?logo=x)](https://x.com/heil_kaizen)

[Website](https://b4ai.xyz) · [Docs](https://docs.b4ai.xyz) · [Install](#install) · [Security](SECURITY.md)

</div>
<div align="center">
  <a href="bench/results-2026-11-30-phase1.md"><picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/tokens-dark.svg">
    <img src=".github/assets/tokens-light.svg" alt="Tokens to read 10 real pages: Playwright MCP 213,802, b4AI full 41,076, b4AI act 14,848" width="350">
  </picture></a>
  &emsp;
  <a href="bench/results-2026-12-03-obscura.md"><picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/memory-dark.svg">
    <img src=".github/assets/memory-light.svg" alt="Peak memory over a 10-site run: Playwright MCP 784 MB, b4AI 491 MB" width="350">
  </picture></a>
</div>

## Benchmarks

Tokens to read 10 real sites, against the real Playwright MCP ([details](bench/results-2026-11-30-phase1.md)):

| | total tokens | compared with Playwright MCP |
|---|---:|---:|
| raw HTML | 2,126,005 | |
| Playwright MCP | 213,802 | 1x |
| b4AI `full` | 41,076 | 5.2x fewer |
| b4AI `act` | 14,848 | 14.4x fewer (median per page: about 7x) |

Peak memory over a run of the same 10 sites was 491 MB, against 784 MB for Playwright MCP
([details](bench/results-2026-12-03-obscura.md), one run). b4AI waits longer for pages to settle, so Playwright
MCP was faster on every page timed in that run.

> **Status: early (0.1).** b4AI is tested most on Linux. Ready-made builds for macOS and Windows are new: please
> [report problems](https://github.com/elwyndraker/b4ai/issues).

## What an agent sees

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

## Features

**Seeing pages**
- Four snapshot modes: `full` (text and elements), `act` (headings and controls only, the cheapest), `read` (main
  content as plain text) and `extract` (tables, repeated items and schema.org data, as JSON).
- Element numbers stay the same while an element is on the page, even when a framework re-renders it.
- Reliable "page is ready" detection from network activity and DOM changes, across frames.
- Embedded frames from other sites (payment forms, sign-in widgets) appear inside the snapshot; popups become tabs.

**Acting**
- Navigate, click, type, choose from dropdowns, upload files, press keys, scroll, go back and forward, take screenshots (at phone, tablet or desktop size, or the whole page).

**Automating** (coming in 0.2.0; [build from source](#install) to try it now)
- **Repeat a task without an AI:** save a session's steps and run them again with `b4ai run`, with no tokens spent.
- **Separate sessions:** `b4ai mcp --port 8080` gives every agent its own cookies, tabs and approvals in one shared
  browser. Four sessions took 513 MB, against about 745 MB for four separate browsers.
- **Built-in agent:** `b4ai agent "your task"` does a task from the terminal with Claude (needs Claude API access).
- **Puppeteer and Playwright** scripts can connect to `b4ai serve`, with ads and blocked sites still blocked.
  Approvals don't apply there. See [scripts and the built-in agent](https://docs.b4ai.xyz/automation/).

**Privacy and safety**
- **Approval before sensitive actions:** paying, sending, deleting, logging in, typing passwords and uploading are
  shown to a person first. If nobody can be asked, the action is refused.
- **Site rules:** allow or block domains, enforced both before the agent acts and inside the browser's network layer.
- **Personal data hidden from the AI:** card numbers, IBANs, US social security numbers, API keys and private keys.
- **Prompt-injection defences:** text a human can't see is removed, instruction-like page text is flagged, and page
  content is wrapped in tags the page can't break out of.
- **Ads, trackers and cookie banners:** blocked with Brave's adblock engine; cookie banners are answered with *reject*.
- **Nothing sent home:** no telemetry. Unless you use `b4ai agent`, the only connections b4AI makes on its own are downloads of public filter and
  scam lists, and a once-a-day look at PyPI for a newer version (off with `B4AI_NO_UPDATE_CHECK=1`).
- **Fresh profile every run**, and an encrypted activity log on your own computer.

**Saved logins**
- Save a site's login once (`b4ai logins add github.com`). When the agent is on the sign-in page, b4AI types the
  username, password and one-time code itself, after you approve: **the AI never sees your password.**
- The key is kept in your system's keychain (macOS Keychain, Windows Credential Manager, Linux Secret Service). You
  choose which logins each agent may use. See [saved logins](https://docs.b4ai.xyz/identity/).

**Signed agent identity**
- `b4ai identity init https://bots.example.com` makes a key, and b4AI signs every request with it (Web Bot Auth), so
  sites and Cloudflare can check which agent is visiting instead of blocking an unknown bot. You publish the public
  key on your own domain; the private key stays in your keychain. See
  [agent identity](https://docs.b4ai.xyz/identity/#a-signed-identity-for-your-agent).

**Crypto wallets (optional)**
- EVM (Ethereum, Base) and Solana wallets the agent can use, with x402 payments for paid pages and APIs.
- **Mainnet only, so it spends real money.** A person approves every signature and transfer by default, hard limits
  apply ($1 a payment, $5 a day by default), and every transaction is decoded, simulated and checked against scam
  lists first. See [wallets and payments](https://docs.b4ai.xyz/wallet/).

## Install

### 1. Get b4AI

b4AI runs on Windows (x64), macOS (Apple Silicon and Intel) and Linux (x64 and ARM). The easiest way on every system is
[uv](https://docs.astral.sh/uv/), a small, free installer for Python tools. You don't need Python first.

**Windows:** open PowerShell and install uv:

```powershell
powershell -ExecutionPolicy ByPass -c "irm https://astral.sh/uv/install.ps1 | iex"
```

**macOS and Linux:** open a terminal and install uv (or `brew install uv` on macOS):

```sh
curl -LsSf https://astral.sh/uv/install.sh | sh
```

**Then, on every system,** open a **new** terminal window and install b4AI:

```sh
uv tool install b4ai
b4ai --version
```

If `b4ai` is "not recognized" or "not found", run `uv tool update-shell` and open a new terminal. Update later with
`uv tool install b4ai@latest`.

Other ways: `pipx install b4ai`; `pip install b4ai` inside a virtual environment (or `py -m pip install b4ai` on
Windows); in your own Python project, `uv add b4ai`. The [install guide](https://docs.b4ai.xyz/) has step-by-step
instructions for each system.

> **Windows Smart App Control:** an error with the code `0xc0e90002` means Smart App Control blocked a program because
> it isn't signed yet. A signed Windows version is in the works.

**Node.js:** the npm package is coming soon.

**Download:** the [latest release](https://github.com/elwyndraker/b4ai/releases/latest) has the program for each
system (`b4ai-<system>.gz`) and a `SHA256SUMS` file. Unpack it (`gunzip`, or 7-Zip on Windows), make it executable
(`chmod +x`) and put it somewhere on your PATH.

<details>
<summary><b>Build from source</b> (needs Rust)</summary>

Install [Rust](https://rustup.rs) if `cargo --version` doesn't work yet. On Linux or macOS:

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

On Windows, run `rustup-init.exe` from [rustup.rs](https://rustup.rs). Then open a new terminal and build b4AI:

```sh
cargo install --locked --git https://github.com/elwyndraker/b4ai b4ai-cli
```

The first build takes a few minutes. If it can't find a C compiler: `sudo apt install build-essential` (Debian,
Ubuntu), `sudo dnf install gcc` (Fedora) or `xcode-select --install` (macOS). On Windows, `rustup-init.exe` offers the
Visual Studio build tools.

</details>

### 2. Set it up

```sh
b4ai setup
```

`b4ai setup` is safe to run again. It:
1. **Gets a browser:** uses a Chromium-family browser you already have, or downloads Google's headless Chrome
   (about 130 MB) into `~/.cache/b4ai/browsers`.
2. **Sets up approvals:** you are asked before payments, sending, deleting and logging in, inside your AI app when it
   can ask, otherwise in a desktop pop-up (macOS dialog, or zenity/kdialog on Linux). Windows has no pop-up yet, so
   there these actions are refused in apps that cannot ask.
3. **Connects your AI apps:** Claude Code, Claude Desktop, Cursor, VS Code, Windsurf, Gemini CLI and Codex. Existing
   settings are kept, with a `.bak` copy of each file it changes.

Use `b4ai setup --dry-run` to see what it would change, or `b4ai setup cursor claude-code` to set up only those apps.
Restart your AI apps afterwards.

### 3. Try it

Ask your AI app: *"Open news.ycombinator.com and tell me the top three stories."* Or from the terminal:

```sh
b4ai open github.com/login               # print a page as an agent sees it
b4ai open en.wikipedia.org --mode read   # main text only
b4ai repl example.com                    # browse by hand; type `help`
b4ai run my-task                         # repeat steps saved with `save my-task`
```

### Update or remove

```sh
uv tool install b4ai@latest     # update (pipx upgrade b4ai, or pip install --upgrade b4ai)
uv tool uninstall b4ai          # remove (pipx uninstall b4ai, or pip uninstall b4ai)
```

## Use it

### In an AI app (MCP)

`b4ai setup` connects your apps for you. To add b4AI by hand, run the command `b4ai` with the argument `mcp`. For
example, in Claude Code:

```sh
claude mcp add b4ai -- b4ai mcp
```

Tools: `browser_navigate`, `browser_snapshot`, `browser_extract`, `browser_click`, `browser_type`, `browser_select`,
`browser_upload`, `browser_login`, `browser_press`, `browser_scroll`, `browser_back`, `browser_tab`, `browser_screenshot`,
`browser_console`, `browser_requests`, `browser_save_script`, `browser_run_script`, `wallet_info`, `wallet_send`, `wallet_fetch`.
See [Connect an AI app](https://docs.b4ai.xyz/mcp/).

### In your own agent (Python and TypeScript SDKs)

```sh
pip install b4ai        # Python
```

The TypeScript SDK is coming to npm soon. Until then, build it from this repository
([instructions](sdk/typescript/README.md)) and install the program with `pip install b4ai`.

```python
from b4ai import Browser

with Browser() as browser:
    print(browser.goto("news.ycombinator.com"))  # the page, with numbered elements
    print(browser.click(3))                      # only what changed
```

```ts
import { Browser } from "b4ai";

const browser = await Browser.launch();
console.log(await browser.goto("news.ycombinator.com"));
await browser.close();
```

Both SDKs come with four example Claude agents: shopping, research, form filling and web-app testing
([Python](sdk/python/examples), [TypeScript](sdk/typescript/examples)). Docs: [Python](https://docs.b4ai.xyz/python/),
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
| `crates/b4ai-cli` | The `b4ai` program: `setup`, `open`, `repl`, `mcp`, `run`, `agent`, `serve`, `bench`, `policy`, `log`, `wallet` |
| `crates/b4ai-core` | Engine-independent agent layer: snapshots, actions, diffs, the `Backend` trait |
| `crates/b4ai-chromium` | Chromium backend: tabs, frames, blocking, cookie banners; `agent.js` builds snapshots in the page |
| `crates/b4ai-cdp` | Minimal Chrome DevTools Protocol client and browser launcher |
| `crates/b4ai-vault` | Saved logins: encrypted vault with its key in the OS keychain, filling sign-in forms, one-time codes; the signed agent identity (Web Bot Auth) |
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
