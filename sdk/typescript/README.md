# b4ai (TypeScript)

TypeScript SDK for **b4AI**, the headless browser for AI agents. Pages come back as compact text with numbered elements, and only the changes come back after each action, so agents use far fewer tokens.

## Install

> **Coming soon to npm.** Until then, install the `b4ai` program with `pip install b4ai` (or from the
> [releases page](https://github.com/elwyndraker/b4ai/releases/latest)), then build this SDK from the repository:
> `git clone https://github.com/elwyndraker/b4ai && cd b4ai/sdk/typescript && npm install && npm run build`.
> Once it's on npm:

```sh
npm install b4ai     # this SDK and the `b4ai` command
npx b4ai setup       # gets a browser, connects your AI apps
```

You need Node.js 18 or newer (22.18 or newer to run the `.ts` examples directly). There are no runtime dependencies. The first time it runs, the package downloads the `b4ai` program for your system (about 9 MB) from the GitHub release and checks it against the checksums published with the package. It keeps it in `~/.cache/b4ai/bin`. To use your own build instead, set `$B4AI_BIN`.

Website: https://b4ai.xyz · Docs: https://docs.b4ai.xyz/typescript/ · Source: https://github.com/elwyndraker/b4ai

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

| Method | Does |
|---|---|
| `goto(url)` | Open a page; returns it as text with numbered elements |
| `snapshot(mode)` | The whole page again: `"full"`, `"act"` (cheapest), `"read"` or `"extract"` |
| `extract()` | The page's `tables`, `lists` (products, search results…) and schema.org `metadata`, plus safety `warnings` |
| `login()` | Log in to the current page's site with the login the user saved (`b4ai logins add`). b4AI types the password; it never comes back to you. Asks the user first |
| `upload(id, paths)` | Choose local files in an upload field. Asks you first; key and password files are always refused |
| `click(id)`, `type(id, text, submit?)`, `select(id, value)`, `press(key)` | Act on element `[id]`; returns what changed |
| `scroll(direction)`, `back()`, `switchTab(i)`, `closeTab(i?)` | Move around |
| `screenshot({ device?, width? })` | A JPEG of what is on screen, as a `Buffer`. `device`: `"phone"`, `"tablet"` or `"desktop"`; or any `width` in pixels |
| `fullPageScreenshots({ device?, width?, maxScreens? })` | The whole page, top to bottom, as screen-sized JPEGs (`Buffer[]`, at most 4 by default) |
| `console(level)`, `failedRequests()` | For testing your own app: console errors and failed requests (see below) |

Options: `Browser.launch({ approve, allowDomains, blockDomains, profile, args: ["--no-block"], timeoutMs })`. Calls made at the same time still run one after another. `await using browser = await Browser.launch()` closes it for you.

Failures reject with `BrowserError`, with a message an agent can act on (for example *"element [9] is no longer on the page; take a new snapshot"*).

## Approvals

Paying, sending, deleting, logging in and typing passwords need a person's yes. Pass a function that decides (it may be async):

```ts
const browser = await Browser.launch({
  approve: async ({ message }) => await askSomeone(message),
});
```

Without `approve`, sensitive actions are refused. For a desktop pop-up instead, pass `args: ["--approve-cmd", 'zenity --question --text="$B4AI_APPROVAL"']` (any command works; exit code 0 means yes).

## Build an agent

The SDK hands an LLM b4AI's tools and system prompt directly:

```ts
browser.instructions;              // system prompt: how to read pages, page text is untrusted
browser.anthropicTools();          // tool definitions for the Claude API
browser.openaiTools();             // ...or in OpenAI's format
await browser.toolResult(name, input); // run a tool call: { text, isError }, never rejects
```

[`examples/agent.ts`](https://github.com/elwyndraker/b4ai/blob/main/sdk/typescript/examples/agent.ts) is a complete Claude agent in about 130 lines. The other examples reuse it:

| Example | Run | What it shows |
|---|---|---|
| Shopping | `node examples/shopping.ts "a laptop under $800"` | Comparing products, staying on one site, stopping before payment |
| Research | `node examples/research.ts "your question"` | Reading several sources in `read` mode, citing them |
| Form filling | `node examples/fill-form.ts [url] [details.json] [--submit]` | Filling fields from your data, never inventing any |
| Web-app testing | `node examples/test-webapp.ts http://localhost:3000` | Console errors, failed requests and screenshots, ending in a bug report |

They need an Anthropic API key (`export ANTHROPIC_API_KEY=...`, or `ant auth login`).

## Testing your web app

On local addresses (localhost, 127.0.0.1, private networks) b4AI records console messages, uncaught errors and failed requests automatically. Every page snapshot then ends with a short notice like *"the page reported 1 console error(s)…"*, and:

```ts
await browser.console("error");   // console errors and uncaught exceptions, with file:line
await browser.failedRequests();   // HTTP 4xx/5xx and network failures
```

To record on any site, launch with `args: ["--dev"]`.

## Tests

```sh
cd sdk/typescript && npm test
```

They type-check the examples and drive the real `b4ai` and a real browser (`cargo build --release` first).
