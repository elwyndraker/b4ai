---
title: Quickstart
description: Install b4AI, connect it to your AI app and open your first page.
---

b4AI is a headless browser built for AI agents. Your agent sees each page as short text with numbered elements, acts on those numbers, and gets back only what changed. A person approves anything sensitive.

:::note[Before the first release]
b4AI is not published yet, so for now you build it from source. Ready-made packages for `pip` and `npm` come with the first release.
:::

## 1. Install

b4AI is built with [Rust](https://rustup.rs). If `cargo --version` doesn't work yet, install Rust first. On Linux or macOS:

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

On Windows, run `rustup-init.exe` from [rustup.rs](https://rustup.rs). Then open a new terminal and install b4AI:

```sh
cargo install --locked --git https://github.com/elwyndraker/b4ai b4ai-cli
```

The first build takes a few minutes. If it says it can't find a C compiler, install one: `sudo apt install build-essential` (Debian, Ubuntu), `sudo dnf install gcc` (Fedora) or `xcode-select --install` (macOS).

## 2. Set up

```sh
b4ai setup
```

`b4ai setup` does three things. It is safe to run again.

1. **Browser.** It uses a Chromium-family browser you already have. If there is none, it downloads Google's headless Chrome (about 130 MB) into `~/.cache/b4ai/browsers` and checks that it starts.
2. **Approvals.** It sets up a desktop pop-up (a macOS dialog, or zenity/kdialog on Linux), so you are asked before payments, messages, deletions and logins.
3. **AI apps.** It adds b4AI to every app it finds: Claude Code, Claude Desktop, Cursor, VS Code, Windsurf, Gemini CLI and Codex. Your other settings are kept, and each file it changes gets a `.bak` copy.

Useful options:

```sh
b4ai setup --dry-run              # show what would change, change nothing
b4ai setup cursor claude-code     # only these apps
```

Restart your AI app afterwards.

## 3. Try it

Ask your AI app something like:

> Open news.ycombinator.com and tell me the top three stories.

Or look at a page yourself from the terminal:

```sh
b4ai open github.com/login
```

```
url: https://github.com/login
title: Sign in to GitHub · GitHub

# Sign in to GitHub
[2] input:text Username or email address
[3] input:password Password
[4] Forgot password?
[5] button Sign in
```

That page costs about 158 tokens. As raw HTML it would be about 19,500.

To browse by hand, use `b4ai repl example.com` and type `help`.

## Next

- [Concepts](/concepts/): snapshots, element numbers and changes.
- [Connect an AI app by hand](/mcp/).
- [Python SDK](/python/) and [TypeScript SDK](/typescript/), for building your own agent.
- [Security model](/security-model/): what b4AI protects against, and what it doesn't.
