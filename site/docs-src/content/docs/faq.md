---
title: FAQ
description: Common questions about b4ai.
---

### Is b4AI a browser I can use myself?

Not really. It is a headless browser, with no window, made for AI agents. You can look at pages with `b4ai open` or `b4ai repl`, but it is built to be driven by an agent.

### Which AI apps does it work with?

Any app that speaks MCP, including Claude Code, Claude Desktop, Cursor, VS Code, Windsurf, Gemini CLI and Codex. `b4ai setup` connects them for you. You can also drive it from Python or TypeScript with any model.

### How is this different from Playwright MCP?

Both control a real browser. b4AI sends far less text: across our ten benchmark sites it used 14.4 times fewer tokens in `act` mode and 5.2 times fewer in `full` mode. After each action it returns only what changed. It also adds a safety layer: approvals, site rules, hidden personal data and prompt-injection defences.

### Does b4AI send my data anywhere?

No. There is no telemetry. It downloads public filter lists every few days and, if you have made a wallet, public scam lists and network data. Once a day it asks PyPI for the newest version number, to tell you when an update is out. See [self-hosting](/self-hosting/) for the full list.

### How do I know when there's an update?

b4AI tells you. After a command finishes in your terminal, it prints one line when a newer version is out, with the command to update. In an AI app, it adds the same note once to a reply, for the AI to pass on. It checks at most once a day. Turn it off with `B4AI_NO_UPDATE_CHECK=1`.

### Does it get past captchas and bot detection?

No, and it doesn't try to. b4AI is for agents acting on your behalf, within sites' rules. See the [acceptable use policy](https://b4ai.xyz/acceptable-use/).

What it does instead is let your agent say who it is. With a [signed identity](/identity/#a-signed-identity-for-your-agent), every request carries your agent's signature, so sites and Cloudflare can recognise it and choose to let it in.

### Can my agent log in to sites?

Yes, without seeing your passwords. Save a login with `b4ai logins add github.com`; when the agent is on the sign-in page, b4AI fills in the username, password and (if you saved the key) the one-time code itself, after asking you. You choose which logins each agent may use. See [saved logins](/identity/).

### Can it spend my money?

Only within the limits you set. The wallet works on mainnets, so it spends real money; by default it can spend at most $1 a payment and $5 a day, and every payment, transfer and signature is shown to you first. See [wallets and payments](/wallet/).

### Is it free?

The open-source version is free. A paid, hosted version is planned for later. See [pricing](https://b4ai.xyz/pricing/).

### Why is it called b4AI?

b4AI is short for "Browser for AI": a browser built for AI agents to read, act and pay on the web. The command is `b4ai`.
