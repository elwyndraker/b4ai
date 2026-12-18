---
title: Concepts
description: Snapshots, element numbers, read modes, changes and untrusted content.
---

## Snapshots

A snapshot is the page as short text. It has the address and title, headings marked with `#`, the visible text, and every link, button and field with a number in brackets:

```
# Sign in to GitHub
[2] input:text Username or email address
[3] input:password Password
[4] Forgot password?
[5] button Sign in
```

- `[4] Forgot password?` is a link. Links show only their text.
- `[5] button Sign in` names its role: `button`, `input:text`, `select`, `checkbox` and so on.
- `[12]terms` inside a sentence is a link within the text.
- Password values are never shown, only `•••`.

## Three modes

| Mode | What the agent gets | When to use it |
|---|---|---|
| `full` | Text, headings and every element (the default) | Most pages |
| `act` | Headings and elements only | Forms and navigation; the cheapest mode |
| `read` | The main text, without menus or footers | Articles, docs, research |
| `extract` | JSON: tables (headers and rows), repeated items such as products or search results (title, link, price, text), and the page's schema.org data | Pulling data out of a page |

Choose a mode with `b4ai open URL --mode read`, the `mode` argument of `browser_snapshot`, or `snapshot("read")` in the SDKs. For `extract` there is also the `browser_extract` tool and `extract()` in the SDKs, which returns the data ready to use. Extracted data comes from the website like any page text: hidden elements are left out, and it goes through the same safety checks.

## Element numbers stay put

An element keeps its number while it is on the page, even when the site's framework redraws it. An agent can read a page once and keep acting on the numbers it saw. If an element is gone, the error says so: *element [9] is no longer on the page; take a new snapshot*.

Elements inside embedded frames from other sites, such as payment forms or sign-in widgets, are numbered from 100001 upwards. They work like any other element.

## Only changes come back

After an action, b4AI returns what changed on the page, not the whole page again:

```
clicked [1]
changes on this page:
- [1] button Add to cart
+ [1] button Added ✓
- Cart: 0 items
+ Cart: 1 items
```

If the action opened a new page, the agent gets the new page's snapshot instead.

## When a page is ready

b4AI waits until the page and its frames have stopped loading and the page has stopped changing. Images, fonts, tracking beacons and prefetches don't hold it up.

## Tabs

Pop-ups open as new tabs, and the agent is moved to them. The `tabs:` line in a snapshot lists open tabs by number. The agent can switch to a tab or close it.

## Page text is untrusted

Anything on a web page may have been written by someone trying to steer your agent. b4AI therefore:

- removes text a person can't see (the same colour as the background, tiny, off-screen or clipped),
- marks visible text that looks like instructions to an AI with `⚠`,
- wraps page content sent over MCP in `<untrusted_page_content>` tags that the page can't break out of.

See the [security model](/security-model/) for the full picture.
