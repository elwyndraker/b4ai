---
title: Python SDK
description: Drive b4AI from Python, and build agents with Claude or other models.
---

:::note[Not on PyPI yet]
Until the first release, install it from the repository.
:::

## Install

```sh
# the b4ai program
cargo install --locked --git https://github.com/elwyndraker/b4ai b4ai-cli
# downloads a browser, connects your AI apps
b4ai setup
# this SDK, plus the Anthropic SDK for the examples
pip install "b4ai[examples] @ git+https://github.com/elwyndraker/b4ai#subdirectory=sdk/python"
```

You need Python 3.9 or newer. The SDK itself has no dependencies. It finds `b4ai` on your `PATH`, or in `$B4AI_BIN`.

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
| `extract()` | A dict of the page's `tables`, `lists` (products, search results…) and schema.org `metadata`, plus safety `warnings` |
| `upload(id, paths)` | Choose local files in an upload field. Asks you first; key and password files are always refused |
| `click(id)`, `type(id, text, submit=False)`, `select(id, value)`, `press(key)` | Act on element `[id]`; returns what changed |
| `scroll(direction)`, `back()`, `switch_tab(i)`, `close_tab(i)` | Move around |
| `screenshot()` | A JPEG of the viewport, as bytes |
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
