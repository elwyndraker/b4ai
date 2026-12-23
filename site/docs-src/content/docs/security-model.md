---
title: Security model
description: What b4AI protects against, how, and where its limits are.
---

b4AI assumes two things can go wrong: a web page tries to steer your agent, or the agent makes a costly mistake. Everything the agent does passes through a safety layer first, and that layer runs outside the page, where the page can't reach it.

## What b4AI protects

| Protection | How it works |
|---|---|
| **Approval before sensitive actions** | Paying, sending or posting, deleting, logging in and typing passwords are shown to a person first, for example: *The AI agent wants to click "Delete account" on example.com (deleting). Allow it?* If nobody can be asked, the action is refused. Typed text is never shown in the question. |
| **Site rules** | `allow` and `block` lists. They are checked before the agent acts, and again in the browser's network layer, so links, redirects, form posts and script navigation can't get around them. |
| **Personal data hidden** | Card numbers (checked with the Luhn checksum) become `[card ••••4242]`. Bank numbers (IBAN), US social security numbers, API keys and private keys are hidden too. Emails and phone numbers can be hidden as well. |
| **Hidden text removed** | Text a person can't see (same colour as the background, tiny, off-screen, clipped) is removed before the agent reads the page. |
| **Injection warnings** | Visible text that looks like instructions to an AI ("ignore previous instructions…") is marked `⚠`, and the agent is told it came from the website. |
| **Untrusted-content tags** | Page content sent over MCP is wrapped in `<untrusted_page_content>` tags that the page can't close early. |
| **Isolated snapshot code** | The code that reads the page runs in a separate JavaScript world that the page can't see or tamper with. |
| **Saved logins** | Passwords saved with `b4ai logins add` are encrypted, with the key in the system keychain. b4AI types them only into the site they were saved for, over https, after a person approves. The AI never sees them. See [saved logins](/identity/). |
| **Fresh profile** | No cookies or logins carry over between runs, unless you choose a folder with `--profile`. |
| **No downloads** | Pages can't download files. |
| **Activity log** | An encrypted record (ChaCha20-Poly1305) of what the agent did, where, and whether it was approved. It never holds page content or typed text. It is kept only on your computer, files older than 30 days are deleted, and `b4ai log wipe` deletes it all. |

The wallet has its own, stricter rules. See [wallets and payments](/wallet/).

## How a person approves

- **In the AI app**, if the app can ask questions (MCP elicitation).
- **With any command**, through `--approve-cmd`. Exit code 0 means yes. `b4ai setup` sets up a desktop pop-up this way.
- **On the terminal**, in `b4ai repl` and `b4ai open`.
- **In your own code**, with the SDKs' `approve` function.
- **Not at all**, with `--approve-all`. Use this only for fully trusted automation. It never applies to the wallet.

## Known limits

We'd rather you know these up front:

- **Sensitive actions are recognised by keywords** from button and link text, in English and about 20 other languages (French, German, Spanish, Portuguese, Italian, Dutch, Polish, Turkish, Russian, Ukrainian, Chinese, Japanese, Korean, Arabic, Hindi, Indonesian, Vietnamese…), plus the contents of forms (password and card fields). A button with an unusual label may still not be caught. Site rules and untrusted-content tags still apply.
- **Injection warnings are a heuristic.** On our test set of 140 planted instructions and 182 ordinary lines (`crates/b4ai-guard/tests/`), it flags 98% with no false alarms. On fresh text it had not been tuned on, it caught about 87%. The real defences are hidden-text removal, the untrusted-content tags, approvals and site rules. No tool can promise to catch every prompt injection.
- **A saved password goes into the site's own page.** That is how signing in works, with b4AI as with a password manager, so the site itself (and its scripts) can read it. b4AI only fills a login into the site it was saved for, over https. Sign-in fields are found by their type, names and labels; on an unusual page b4AI may not find them, and then it fills in nothing.
- **Saved logins live in the b4ai program's memory while it fills them in.** A separate process for secrets is planned.
- **The log key is a file** (`~/.config/b4ai/audit.key`) that only you can read. It will move to the operating system's keychain.
- **Site rules cover pages, not every request.** They apply to pages and tabs, not to every image or script a page loads, since that would break most sites.
- **`b4ai serve` (0.2.0+) bypasses the safety layer.** Puppeteer and Playwright scripts control the browser directly. Only ad blocking and site rules apply there. See [scripts](/automation/#puppeteer-and-playwright).
- **`b4ai agent` (0.2.0+) sends pages to the Claude API**, like any AI app you connect. Personal data is hidden first.
- **No outside audit yet.** b4AI has not been reviewed by an outside security firm. An audit is planned before any use with real money.

Found a problem? See [security](https://b4ai.xyz/security/) for how to report it.
