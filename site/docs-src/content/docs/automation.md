---
title: Scripts and the built-in agent
description: Repeat a task without an AI, give a task to the built-in agent, and connect Puppeteer or Playwright.
---

:::note
Everything on this page is part of 0.2.0, which isn't released yet. To try it now, [build b4AI from source](https://github.com/elwyndraker/b4ai#install).
:::

## Repeat a task without an AI

b4AI remembers the steps of a session. Save them once, then repeat them as often as you like without a model, and without paying for tokens.

In an AI app, do the task and ask the AI to save it as a script. Or record it by hand:

```
$ b4ai repl example.com
b4ai> click 1
b4ai> save my-task
$ b4ai run my-task
```

- Elements are found again by role and name ("button Search"), not by number, so small page changes don't matter. Each step waits up to 10 seconds for its element. If a step fails, the script stops there and says which one.
- **Passwords and card numbers are never saved.** The script asks for them by name: `b4ai run my-task --var card_number=...`. Values given this way can end up in your shell history. For signing in, use a [saved login](/identity/) instead.
- **Other text you typed, and the addresses you opened, are saved** in the script, in a file only you can read. Look through it before you share it.
- The same rules apply as for an agent: paying, sending, deleting and logging in still ask a person.

Scripts are JSON files in `~/.local/share/b4ai/scripts`. `b4ai run` also takes a path to a file.

## The built-in agent

```sh
ant auth login   # or set ANTHROPIC_API_KEY, ant CLI: https://platform.claude.com/docs/en/cli-sdks-libraries/cli/quickstart
b4ai agent "Find the three newest posts on example.com and list their titles"
```

The agent runs on your computer and uses the same tools, policy and approvals as an AI app would. It uses Claude, and Anthropic bills you for the tokens. The pages it reads are sent to the Claude API, after b4AI has hidden personal data. If you already use b4AI in Claude Code, Cursor or another AI app, you don't need it.

- `--model` chooses the Claude model (default `claude-opus-5-6`, which needs an account with 30-day data retention).
- `--max-turns` stops it after that many replies (default 50).
- `--save <NAME>` saves the steps as a script when the task is done.
- If Claude's safety checks stop a request, another Claude model may take over.

## Puppeteer and Playwright

```sh
b4ai serve
```

Then connect your existing script instead of launching a browser:

```js
const browser = await chromium.connectOverCDP('http://127.0.0.1:9222');              // Playwright
const browser = await puppeteer.connect({ browserURL: 'http://127.0.0.1:9222' });    // Puppeteer
```

Ads, trackers and the sites your policy blocks stay blocked in every tab.

**Scripts have full control of this browser.** They talk to Chrome directly, so approvals, hidden personal data, saved logins, the wallet and the activity log don't apply. Any program on your computer can connect while it runs. Use it for scripts you wrote, and MCP or the SDKs for AI agents.
