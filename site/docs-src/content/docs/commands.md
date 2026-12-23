---
title: Commands
description: Every b4AI command and option.
---

```
b4ai [OPTIONS] <COMMAND>
```

## Commands

Items marked 0.2.0+ aren't released yet. To try them now, [build b4AI from source](https://github.com/elwyndraker/b4ai#install).

| Command | Does |
|---|---|
| `b4ai doctor` | Check browser connectivity, policy, cached filter lists and MCP configuration without rewriting settings (0.1.5+) |
| `b4ai update` | Update a uv tool installation (0.1.5+). For earlier versions use [Upgrade b4AI](/upgrade/) |
| `b4ai setup [APPS]...` | Get a browser and connect b4AI to your AI apps. Apps: `claude-code`, `claude-desktop`, `cursor`, `vscode`, `windsurf`, `gemini`, `codex`. Also `--dry-run`, `--no-popup`, `--skip-browser` |
| `b4ai open <URL>` | Open a page and print its snapshot. `--mode full\|act\|read\|extract` |
| `b4ai repl [URL]` | Browse from the terminal. Approvals are asked on the terminal |
| `b4ai mcp` | Run as an MCP server over stdio, for AI apps. `--port N` (0.2.0+) serves it over HTTP instead, with [a separate session per client](/mcp/#several-agents-at-once-http). Also `--host`, `--max-sessions` |
| `b4ai run <SCRIPT>` | Repeat saved steps without an AI, and print the final page (0.2.0+). `--var name=value`, `--mode`. See [repeat a task](/automation/#repeat-a-task-without-an-ai) |
| `b4ai agent "<TASK>"` | Do a task with the [built-in agent](/automation/#the-built-in-agent) (Claude, 0.2.0+). `--model`, `--max-turns`, `--save <NAME>` |
| `b4ai serve` | Start a browser that [Puppeteer and Playwright](/automation/#puppeteer-and-playwright) connect to (0.2.0+). `--port` (default 9222) |
| `b4ai bench [URLS]...` | Compare token cost against raw HTML, page text and an accessibility tree. `--file`, `--playwright`, `--obscura <PATH>` |
| `b4ai install-browser` | Download or refresh b4AI’s managed headless Chrome. Explicit browser paths still take priority |
| `b4ai policy` | Show the safety policy in effect. `b4ai policy init` writes a commented policy file |
| `b4ai log` | Show the local activity log. `--days N` (default 7). `b4ai log wipe` deletes the log and its key |
| `b4ai logins ...` | Save the logins the agent may use: `add <site>` (`--username`, `--code`), `list`, `remove <site>`, `forget --yes`. See [saved logins](/identity/) |
| `b4ai wallet ...` | Manage the agent's crypto wallets. See [wallets and payments](/wallet/) |
| `b4ai identity ...` | The agent's signed identity (Web Bot Auth): `init <https address>` (`--key-file`), `directory` (`--out`, `--days`), `check`, `show`, `forget --yes`. See [agent identity](/identity/#a-signed-identity-for-your-agent) |

## Options

These work with every command.

| Option | Does |
|---|---|
| `--allow-domain <DOMAIN>` | Only allow these sites and their subdomains. Repeatable |
| `--block-domain <DOMAIN>` | Never allow these sites. Repeatable |
| `--approve-cmd <COMMAND>` | A command that asks a person; exit code 0 means yes. The question is in `$B4AI_APPROVAL` |
| `--approve-all` | Approve every sensitive action without asking. Only for fully trusted automation. Does not apply to the wallet |
| `--policy <FILE>` | Safety policy file (default: `~/.config/b4ai/policy.toml` if it exists) |
| `--use-login <SITE>` | Only let the agent use the saved logins for these sites, instead of the policy file's list. Repeatable |
| `--profile <DIR>` | Keep cookies and logins in this folder between runs (default: a fresh profile every run) |
| `--no-log` | Don't write the activity log |
| `--no-wallet` | Don't offer the wallet to pages, and don't pay for pages |
| `--no-identity` | Don't sign requests with the agent's identity |
| `--no-block` | Don't block ads and trackers |
| `--no-cookie-reject` | Leave cookie banners alone |
| `--dev` | Record console messages and failed requests on every site, not just local ones |
| `--max-chars <N>` | Size limit for one snapshot, in characters (default 24000) |
| `--chrome <PATH>` | Path to a Chromium binary (default: found automatically, or `$B4AI_CHROME`) |
| `--connect <WS_URL>` | Drive an already-running browser over CDP instead of launching one |

## The terminal browser (`b4ai repl`)

```
go <url>              open a page
click <n>             click element [n]
type <n> <text>       type into element [n]
submit <n> <text>     type, then press Enter
select <n> <option>   choose a dropdown option
press <key>           Enter, Tab, Escape, ArrowDown...
scroll [up|down|top|bottom]
back | forward | reload
login                 log in to this page's site with its saved login (asks first)
save <name>           save the steps so far as a script, for `b4ai run <name>` (0.2.0+)
wait <visible|hidden|enabled> <CSS selector>   wait up to 10 seconds (0.2.0+)
wait <text|url> <substring>                    wait for text or an address (0.2.0+)
tab <n>               switch to tab n
closetab [n]          close tab n (default: this one)
upload <n> <file>...  choose files in an upload field (asks first; quote paths with spaces: "my file.pdf")
snap [full|act|read|extract]  full snapshot (extract: tables and lists as JSON)
shot [phone|tablet|desktop|WIDTH] [full] [file.jpg]
                      save a screenshot; full: the whole page as
                      file.jpg, file-2.jpg... (e.g. shot phone full home.jpg)
quit
```

## Environment variables

| Variable | Does |
|---|---|
| `B4AI_CHROME` | Path to the browser to use |
| `B4AI_BIN` | Where the SDKs find the `b4ai` program |
| `B4AI_WALLET_PASSPHRASE` | The wallet passphrase, instead of typing it |
| `B4AI_WALLET_IMPORT_KEY` | A key for `b4ai wallet import`, instead of typing it |
| `B4AI_VAULT_PASSPHRASE` | The passphrase for saved logins, where there is no system keychain. AI apps need it in their settings for b4ai |
| `B4AI_LOGIN_PASSWORD`, `B4AI_LOGIN_TOTP` | The password and two-step key for `b4ai logins add`, instead of typing them |
| `B4AI_TOKEN` | The secret that clients of `b4ai mcp --port` must send. Required to listen on anything but this computer |
| `ANTHROPIC_API_KEY` | Access to the Claude API for `b4ai agent`, if you haven't signed in with `ant auth login` |
| `B4AI_CONFIG_DIR` | Where the policy file and log key live (default `~/.config/b4ai`) |
| `B4AI_DATA_DIR` | Where saved logins, saved scripts, the identity, wallets and the activity log live (default `~/.local/share/b4ai`) |
| `B4AI_CACHE_DIR` | Where filter lists, scam lists, downloaded browsers and the last update check live (default `~/.cache/b4ai`) |
| `B4AI_NO_UPDATE_CHECK=1` | Don't check for a newer version, and don't show the update note |
| `B4AI_DEBUG=1` | Print internal details |

b4AI sets two variables for the `--approve-cmd` command: `B4AI_APPROVAL`, the question, and `B4AI_APPROVAL_SITE`, the site it is about.
