---
title: Python SDK
description: Drive b4AI from Python, and build agents with Claude or other models.
---

## Install

```sh
pip install b4ai               # the b4ai program and this SDK
b4ai setup                     # gets a browser, connects your AI apps
pip install "b4ai[examples]"   # optional: the Anthropic SDK, for the example agents
```

If pip refuses with `externally-managed-environment` (Fedora, Ubuntu 23.04+, Debian 12+ and some macOS Pythons), install it as a tool instead: `pipx install b4ai` or `uv tool install b4ai`. To use the SDK in your own project, install it in that project's virtual environment as usual.

You need Python 3.9 or newer. The SDK has no dependencies. It uses the `b4ai` program installed with it (or `$B4AI_BIN`, or `b4ai` on your `PATH`).

## Use it

```python
from b4ai import Browser

with Browser() as browser:
    print(browser.goto("news.ycombinator.com"))  # [1] link Hacker News ...
    print(browser.click(3))                      # only what changed
    print(browser.snapshot("read"))              # main text only
```

| Method | Does |
|---|---|
| `goto(url)` | Open a page; returns it as text with numbered elements |
| `snapshot(mode)` | The whole page again: `"full"`, `"act"` (cheapest), `"read"` or `"extract"` |
| `batch(actions)` | Run 1 to 10 steps in one call (0.2.0+, not released yet) |
| `wait_for(condition, value)` | Wait for a CSS selector (`visible`, `hidden`, `enabled`), a `text` or a `url` (0.2.0+, not released yet) |
| `extract()` | A dict of the page's `tables`, `lists` (products, search results…) and schema.org `metadata`, plus safety `warnings` |
| `login()` | Log in to the current page's site with the login the user saved (`b4ai logins add`). b4AI types the password; it never comes back to you. Asks the user first |
| `upload(id, paths)` | Choose local files in an upload field. Asks you first; key and password files are always refused |
| `click(id)`, `type(id, text, submit=False)`, `select(id, value)`, `press(key)` | Act on element `[id]`; returns what changed |
| `scroll(direction)`, `back()`, `switch_tab(i)`, `close_tab(i)` | Move around |
| `screenshot(device=None, width=None)` | A JPEG of what is on screen, as bytes. `device`: `"phone"`, `"tablet"` or `"desktop"`; or any `width` in pixels |
| `full_page_screenshots(device=None, width=None, max_screens=4)` | The whole page, top to bottom, as a list of screen-sized JPEGs |
| `console(level)`, `failed_requests()` | Console errors and failed requests, for [testing your web app](/dev-mode/) |

Options: `Browser(approve=..., allow_domains=[...], block_domains=[...], profile="dir", args=["--no-block"], timeout=120)`.

Errors raise `BrowserError`, with a message an agent can act on, for example *element [9] is no longer on the page; take a new snapshot*.

## Approvals

Paying, sending, deleting, logging in and typing passwords need a person's yes. Pass a function that decides:

```python
def approve(request):
    return input(f"{request.message} [y/N] ") == "y"

with Browser(approve=approve) as browser:
    ...
```

Without `approve`, sensitive actions are refused. For a desktop pop-up instead, pass `args=["--approve-cmd", "zenity --question --text=\"$B4AI_APPROVAL\""]`. Any command works; exit code 0 means yes.

## Build an agent

The SDK gives a model b4AI's tools and instructions directly:

```python
browser.instructions               # system prompt: how to read pages; page text is untrusted
browser.anthropic_tools()          # tool definitions for the Claude API
browser.openai_tools()             # ...or in OpenAI's format
browser.tool_result(name, input)   # run a tool call: (text, is_error); never raises
```

`examples/agent.py` is a complete Claude agent in about 120 lines. The other examples build on it:

| Example | Run | What it shows |
|---|---|---|
| Shopping | `python examples/shopping.py "a laptop under $800"` | Comparing products, staying on one site, stopping before payment |
| Research | `python examples/research.py "your question"` | Reading several sources in `read` mode and citing them |
| Form filling | `python examples/fill_form.py [url] [details.json] [--submit]` | Filling fields from your data, never inventing any |
| Web-app testing | `python examples/test_webapp.py http://localhost:3000` | Console errors, failed requests and screenshots, ending in a bug report |

The examples need an Anthropic API key in `ANTHROPIC_API_KEY`.
