---
title: Connect an AI app (MCP)
description: Add b4AI to Claude, Cursor, VS Code and other MCP clients by hand, and the tools it offers.
---

`b4ai setup` does this for you. To do it yourself, add an MCP server that runs the `b4ai` program with the argument `mcp`.

## Claude Code

```sh
claude mcp add b4ai -- /path/to/b4ai mcp
```

## Other apps (JSON config)

Most apps take an entry like this. Check your app's MCP settings for where the file lives.

```json
{
  "mcpServers": {
    "b4ai": { "command": "/path/to/b4ai", "args": ["mcp"] }
  }
}
```

Options go after `mcp`, for example `["mcp", "--allow-domain", "example.com"]`. All options are listed in the [command reference](/commands/).

## Approvals in MCP

If your app can ask you questions itself (MCP "elicitation"), the approval question appears there. Otherwise b4AI uses the command given with `--approve-cmd`, such as a desktop pop-up. If nobody can be asked, sensitive actions are refused.

## Recover after a browser interruption

Starting in 0.1.5, if b4AI reports that the browser disconnected, a page crashed or browser events were lost, call `browser_snapshot` with `mode` set to `full`. Use the element numbers from that new snapshot. b4AI withholds new browser actions until it has returned a full view.

- After event loss, b4AI checks live tabs and frames without reloading the page.
- After a page crash, it keeps surviving tabs and opens a blank tab if none remain.
- After a browser disconnect, it restarts local Chrome or tries the same remote endpoint. Recovery starts in a blank tab. An interrupted temporary profile may lose its login state.

**Check the outcome before repeating anything.** b4AI never automatically repeats the interrupted action. If a form submission or payment was in progress, check its status separately, even if the new tab is blank.

If the MCP request queue fills up, b4AI returns an error for each rejected request. Those requests did not run. Wait for outstanding requests to finish before sending more.

## Tools

| Tool | Does |
|---|---|
| `browser_navigate` | Open a URL; returns the snapshot. `url` |
| `browser_snapshot` | The whole current page again. `mode`: `full`, `act`, `read` or `extract` |
| `browser_extract` | Tables, repeated items (products, search results) and schema.org data, as JSON |
| `browser_click` | Click element `id`; returns what changed |
| `browser_type` | Replace the text in field `id` with `text`; `submit: true` presses Enter afterwards |
| `browser_select` | Choose option `value` (its visible text) in dropdown `id` |
| `browser_upload` | Choose local files (`paths`) in upload field `id`, or the button beside a hidden one. Asks you first; key and password files are always refused |
| `browser_login` | Log in to the current page's site with the login you saved (`b4ai logins add`). b4AI types the password itself; the AI never sees it. Asks you first. See [saved logins](/identity/) |
| `browser_press` | Press a `key`: Enter, Tab, Escape, ArrowDown, PageDown… |
| `browser_scroll` | Scroll `direction`: `down`, `up`, `top` or `bottom` |
| `browser_back` | Go back to the previous page |
| `browser_tab` | `action`: `switch` or `close`, with the tab's `index` |
| `browser_screenshot` | Pictures of the page, for visual checks. Optional `device` (`phone`, `tablet`, `desktop`) or `width` (320 to 3840) to see it at another screen size; `full_page` for the whole page as several screen-sized pictures, top to bottom (`max_screens`, default 4, up to 10). Each picture costs far more tokens than a snapshot |
| `browser_console` | Console messages and errors on the current page (see [testing your web app](/dev-mode/)) |
| `browser_requests` | Failed requests on the current page |
| `wallet_info` | Wallet addresses, balances and spending limits |
| `wallet_send` | Send coins or USDC; always asks you first. `network`, `to`, `amount`, `token` |
| `wallet_fetch` | Fetch an API and pay with x402 within your limits. `url`, `method`, `body`, `max_usd` |
