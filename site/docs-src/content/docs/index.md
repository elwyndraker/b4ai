---
title: Quickstart
description: Install b4AI, connect it to your AI app and open your first page.
---

b4AI is a headless browser built for AI agents. Your agent sees each page as short text with numbered elements, acts on those numbers, and gets back only what changed. A person approves anything sensitive.

## 1. Install

b4AI runs on Linux (x64 and ARM), macOS (Apple Silicon and Intel) and Windows (x64). Pick one:

With Python 3.9 or newer, this installs the `b4ai` program and the Python SDK:

```sh
pip install b4ai
```

**No Python yet?** Windows doesn't come with it, so `pip` is "not recognized". The quickest way in is [uv](https://docs.astral.sh/uv/), a small Python tool installer. In Windows PowerShell:

```powershell
powershell -ExecutionPolicy ByPass -c "irm https://astral.sh/uv/install.ps1 | iex"
```

On macOS or Linux: `curl -LsSf https://astral.sh/uv/install.sh | sh`. Then open a **new** terminal and run `uv tool install b4ai`. (If `b4ai` is then "not recognized", run `uv tool update-shell` and open a new terminal again.)

If pip refuses with `externally-managed-environment` (Fedora, Ubuntu 23.04+, Debian 12+ and some macOS Pythons), install it as a tool instead: `pipx install b4ai` or `uv tool install b4ai`.

Ready-made downloads for each system are also on the [releases page](https://github.com/elwyndraker/b4ai/releases/latest): unpack with `gunzip`, make it executable and put it on your `PATH`. The npm package for Node.js is coming soon.

To build it yourself instead, install [Rust](https://rustup.rs) and run:

```sh
cargo install --locked --git https://github.com/elwyndraker/b4ai b4ai-cli
```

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
