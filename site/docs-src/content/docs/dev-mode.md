---
title: Testing your web app
description: Console errors, failed requests and screenshots for agents that build websites.
---

When your agent builds a website, it needs to see what broke. On local addresses (`localhost`, `127.0.0.1` and private networks) b4AI records console messages, uncaught errors and failed requests automatically.

Each snapshot then ends with a short notice, such as *the page reported 1 console error(s)…*, and the agent reads the details:

| MCP tool | Python | TypeScript | Returns |
|---|---|---|---|
| `browser_console` | `console("error")` | `console("error")` | Console messages and uncaught errors, with file and line |
| `browser_requests` | `failed_requests()` | `failedRequests()` | HTTP 4xx/5xx responses and network failures |
| `browser_screenshot` | `screenshot()`, `full_page_screenshots()` | `screenshot()`, `fullPageScreenshots()` | JPEGs of the page, at phone, tablet, desktop or any width, or the whole page top to bottom |

The level can be `error`, `warning` or `all`.

## Other sites

Add `--dev` to record on every site. It is off by default elsewhere, because the browser feature it relies on can be noticed by bot-detection scripts.

## Example

`examples/test_webapp.py` (Python) and `examples/test-webapp.ts` (TypeScript) are agents that click through a local app and end with a bug report.
