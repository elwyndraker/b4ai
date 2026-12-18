# b4ai (Python)

Python SDK for **b4AI**, the headless browser for AI agents. Pages come back as compact text with numbered elements, and only the changes come back after each action, so agents use far fewer tokens.

## Install

```sh
pip install b4ai               # the b4ai program and this SDK
b4ai setup                     # gets a browser, connects your AI apps
pip install "b4ai[examples]"   # optional: the Anthropic SDK, for the example agents
```

If pip refuses with `externally-managed-environment` (Fedora, Ubuntu 23.04+, Debian 12+ and some macOS Pythons), install it as a tool instead: `pipx install b4ai` or `uv tool install b4ai`. To use the SDK in your own project, install it in that project's virtual environment as usual.

You need Python 3.9 or newer. The SDK has no dependencies. It uses the `b4ai` program installed with it (or `$B4AI_BIN`, or `b4ai` on your PATH).

Website: https://b4ai.xyz · Docs: https://docs.b4ai.xyz/python/ · Source: https://github.com/elwyndraker/b4ai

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
| `login()` | Log in to the current page's site with the login the user saved (`b4ai logins add`). b4AI types the password; it never comes back to you. Asks the user first |
| `upload(id, paths)` | Choose local files in an upload field. Asks you first; key and password files are always refused |
| `click(id)`, `type(id, text, submit=False)`, `select(id, value)`, `press(key)` | Act on element `[id]`; returns what changed |
| `scroll(direction)`, `back()`, `switch_tab(i)`, `close_tab(i)` | Move around |
| `screenshot(device=None, width=None)` | A JPEG of what is on screen, as bytes. `device`: `"phone"`, `"tablet"` or `"desktop"`; or any `width` in pixels |
| `full_page_screenshots(device=None, width=None, max_screens=4)` | The whole page, top to bottom, as a list of screen-sized JPEGs |
| `console(level)`, `failed_requests()` | For testing your own app: console errors and failed requests (see below) |

Options: `Browser(approve=..., allow_domains=[...], block_domains=[...], profile="dir", args=["--no-block"], timeout=120)`.

Errors raise `BrowserError`, with a message an agent can act on (for example *"element [9] is no longer on the page; take a new snapshot"*).

## Approvals

Paying, sending, deleting, logging in and typing passwords need a person's yes. Pass a function that decides:

```python
def approve(request):
    return input(f"{request.message} [y/N] ") == "y"

with Browser(approve=approve) as browser:
    ...
```

Without `approve`, sensitive actions are refused. For a desktop pop-up instead, pass `args=["--approve-cmd", "zenity --question --text=\"$B4AI_APPROVAL\""]` (any command works; exit code 0 means yes).

## Build an agent

The SDK hands an LLM b4AI's tools and system prompt directly:

```python
browser.instructions          # system prompt: how to read pages, page text is untrusted
browser.anthropic_tools()     # tool definitions for the Claude API
browser.openai_tools()        # ...or in OpenAI's format
browser.tool_result(name, input)   # run a tool call: (text, is_error), never raises
```

[`examples/agent.py`](https://github.com/elwyndraker/b4ai/blob/main/sdk/python/examples/agent.py) is a complete Claude agent in about 120 lines. The other examples reuse it:

| Example | Run | What it shows |
|---|---|---|
| Shopping | `python examples/shopping.py "a laptop under $800"` | Comparing products, staying on one site, stopping before payment |
| Research | `python examples/research.py "your question"` | Reading several sources in `read` mode, citing them |
| Form filling | `python examples/fill_form.py [url] [details.json] [--submit]` | Filling fields from your data, never inventing any |
| Web-app testing | `python examples/test_webapp.py http://localhost:3000` | Console errors, failed requests and screenshots, ending in a bug report |

They need an Anthropic API key (`export ANTHROPIC_API_KEY=...`, or `ant auth login`).

## Testing your web app

On local addresses (localhost, 127.0.0.1, private networks) b4AI records console messages, uncaught errors and failed requests automatically. Every page snapshot then ends with a short notice like *"the page reported 1 console error(s)…"*, and:

```python
browser.console("error")    # console errors and uncaught exceptions, with file:line
browser.failed_requests()   # HTTP 4xx/5xx and network failures
```

To record on any site, start with `Browser(args=["--dev"])`.

## Tests

```sh
cd sdk/python && python -m unittest discover -s tests
```

They drive the real `b4ai` and a real browser (`cargo build --release` first).
