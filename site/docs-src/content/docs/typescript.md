---
title: TypeScript SDK
description: Drive b4AI from Node.js, and build agents with Claude or other models.
---

## Install

:::note[Coming soon to npm]
Until the npm package is out, install the `b4ai` program with `pip install b4ai` (or from the [releases page](https://github.com/elwyndraker/b4ai/releases/latest)) and build the SDK from the repository:

```sh
git clone https://github.com/elwyndraker/b4ai
cd b4ai/sdk/typescript && npm install && npm run build
```
:::

Once it's on npm:

```sh
npm install b4ai     # this SDK and the `b4ai` command
npx b4ai setup       # gets a browser, connects your AI apps
```

You need Node.js 18 or newer (22.18 or newer to run the `.ts` examples directly). There are no runtime dependencies. The first time it runs, the package downloads the `b4ai` program for your system (about 9 MB) from the GitHub release and checks it against the checksums published with the package. It keeps it in `~/.cache/b4ai/bin`. To use your own build instead, set `$B4AI_BIN`.

## Use it

```ts
import { Browser } from "b4ai";

const browser = await Browser.launch();
try {
  console.log(await browser.goto("news.ycombinator.com")); // [1] link Hacker News ...
  console.log(await browser.click(3));                     // only what changed
  console.log(await browser.snapshot("read"));             // main text only
} finally {
  await browser.close();
}
```

`await using browser = await Browser.launch()` closes it for you.

| Method | Does |
|---|---|
| `goto(url)` | Open a page; returns it as text with numbered elements |
| `snapshot(mode)` | The whole page again: `"full"`, `"act"` (cheapest), `"read"` or `"extract"` |
| `batch(actions)` | Run 1 to 10 steps in one call (0.2.0+, not released yet) |
| `waitFor(condition, value)` | Wait for a CSS selector (`visible`, `hidden`, `enabled`), a `text` or a `url` (0.2.0+, not released yet) |
| `extract()` | The page's `tables`, `lists` (products, search results…) and schema.org `metadata`, plus safety `warnings` |
| `login()` | Log in to the current page's site with the login the user saved (`b4ai logins add`). b4AI types the password; it never comes back to you. Asks the user first |
| `upload(id, paths)` | Choose local files in an upload field. Asks you first; key and password files are always refused |
| `click(id)`, `type(id, text, submit?)`, `select(id, value)`, `press(key)` | Act on element `[id]`; returns what changed |
| `scroll(direction)`, `back()`, `switchTab(i)`, `closeTab(i?)` | Move around |
| `screenshot({ device?, width? })` | A JPEG of what is on screen, as a `Buffer`. `device`: `"phone"`, `"tablet"` or `"desktop"`; or any `width` in pixels |
| `fullPageScreenshots({ device?, width?, maxScreens? })` | The whole page, top to bottom, as screen-sized JPEGs (`Buffer[]`, at most 4 by default) |
| `console(level)`, `failedRequests()` | Console errors and failed requests, for [testing your web app](/dev-mode/) |

Options: `Browser.launch({ approve, allowDomains, blockDomains, profile, args: ["--no-block"], timeoutMs })`. Calls made at the same time still run one after another.

Failures reject with `BrowserError`, with a message an agent can act on.

## Approvals

Pass a function that decides. It may be async:

```ts
const browser = await Browser.launch({
  approve: async ({ message }) => await askSomeone(message),
});
```

Without `approve`, sensitive actions are refused. For a desktop pop-up instead, pass `args: ["--approve-cmd", 'zenity --question --text="$B4AI_APPROVAL"']`.

## Build an agent

```ts
browser.instructions;                  // system prompt: how to read pages; page text is untrusted
browser.anthropicTools();              // tool definitions for the Claude API
browser.openaiTools();                 // ...or in OpenAI's format
await browser.toolResult(name, input); // run a tool call: { text, isError }; never rejects
```

`examples/agent.ts` is a complete Claude agent in about 130 lines. The other examples build on it:

| Example | Run |
|---|---|
| Shopping | `node examples/shopping.ts "a laptop under $800"` |
| Research | `node examples/research.ts "your question"` |
| Form filling | `node examples/fill-form.ts [url] [details.json] [--submit]` |
| Web-app testing | `node examples/test-webapp.ts http://localhost:3000` |

The examples need an Anthropic API key in `ANTHROPIC_API_KEY`.
