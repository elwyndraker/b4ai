---
title: Quickstart
description: Install b4AI, connect it to your AI app and open your first page.
---

b4AI is a headless browser built for AI agents. Your agent sees each page as short text with numbered elements, acts on those numbers, and gets back only what changed. A person approves anything sensitive.

## 1. Install

Already installed? [Upgrade b4AI](/upgrade/).

b4AI runs on Windows (x64), macOS (Apple Silicon and Intel) and Linux (x64 and ARM). The easiest way on every system is [uv](https://docs.astral.sh/uv/), a small, free installer for Python tools: you don't need Python first, uv fetches what it needs. Follow the steps for your system.

### Windows

1. Open **PowerShell** (Start menu, type "PowerShell") and install uv:

   ```powershell
   powershell -ExecutionPolicy ByPass -c "irm https://astral.sh/uv/install.ps1 | iex"
   ```

2. **Close PowerShell and open a new one**, so it finds the new command. Install b4AI:

   ```powershell
   uv tool install b4ai
   ```

3. Check it works:

   ```powershell
   b4ai --version
   ```

   If `b4ai` is "not recognized", run `uv tool update-shell`, open a new PowerShell and try again.

Already use Python on Windows? `py -m pip install b4ai` works too.

:::caution[Smart App Control]
If you see an error with the code `0xc0e90002`, Windows **Smart App Control** blocked a program because it isn't signed yet. You can check it under Windows Security → App & browser control → Smart App Control. A signed Windows version is in the works.
:::

### macOS

1. Open **Terminal** (Applications → Utilities) and install uv:

   ```sh
   curl -LsSf https://astral.sh/uv/install.sh | sh
   ```

   With [Homebrew](https://brew.sh) you can run `brew install uv` instead.

2. **Open a new Terminal window** and install b4AI:

   ```sh
   uv tool install b4ai
   ```

3. Check it works: `b4ai --version`. If it is "not found", run `uv tool update-shell` and open a new window.

It runs natively on both Apple Silicon (M1 and later) and Intel Macs.

### Linux

1. Install uv:

   ```sh
   curl -LsSf https://astral.sh/uv/install.sh | sh
   ```

2. Open a new terminal and install b4AI:

   ```sh
   uv tool install b4ai
   ```

3. Check it works: `b4ai --version`. If it is "not found", run `uv tool update-shell` and open a new terminal.

Prefer pipx? `pipx install b4ai` does the same (`sudo apt install pipx` on Debian and Ubuntu, `sudo dnf install pipx` on Fedora). Plain `pip install b4ai` works inside a virtual environment; outside one, many distributions refuse it with `externally-managed-environment`, which is why uv or pipx is the better choice.

### Using b4AI from your own Python code

Install it into your project like any package: `pip install b4ai` in a virtual environment, or `uv add b4ai`. This gives you both the Python SDK and the `b4ai` program. The TypeScript SDK is coming to npm soon.

### Update or remove

To [upgrade b4AI and its MCP server](/upgrade/) with uv, run this command even if you installed a specific version.

```sh
uv tool install b4ai@latest
```

Restart your AI app to load the new version. If you installed with pipx, use `pipx upgrade b4ai` instead.

To remove b4AI, run `uv tool uninstall b4ai` or `pipx uninstall b4ai`, depending on how you installed it.

### Other ways

- **Download the program**: the [releases page](https://github.com/elwyndraker/b4ai/releases/latest) has it for each system (`b4ai-<system>.gz`), with a `SHA256SUMS` file to check it. Unpack it (`gunzip`, or 7-Zip on Windows), make it executable (`chmod +x` on macOS and Linux) and put it in a folder on your `PATH`.
- **Build it yourself**: install [Rust](https://rustup.rs), then run:

  ```sh
  cargo install --locked --git https://github.com/elwyndraker/b4ai b4ai-cli
  ```

## 2. Set up

```sh
b4ai setup
```

`b4ai setup` does three things. It is safe to run again.

1. **Browser.** It uses a Chromium-family browser you already have. If there is none, it downloads Google's headless Chrome (about 130 MB) into `~/.cache/b4ai/browsers` and checks that it starts.
2. **Approvals.** You are asked before payments, messages, deletions and logins: inside your AI app when it can ask, otherwise in a desktop pop-up (a macOS dialog, or zenity/kdialog on Linux). Windows has no pop-up yet, so there these actions are refused in apps that cannot ask.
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
