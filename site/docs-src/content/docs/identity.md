---
title: Saved logins and agent identity
description: Let your agent log in to sites as you, without the AI ever seeing your passwords.
---

Your agent's identity is **yours to give**. You choose which of your logins it may use, and b4AI types the password itself, so it never reaches the AI.

## Save a login

```sh
b4ai logins add github.com                 # asks for the username and password (not shown as you type)
b4ai logins add github.com --code          # also save the two-step key, for one-time codes
b4ai logins list                           # sites and usernames, never passwords
b4ai logins remove github.com
b4ai logins forget --yes                   # delete every saved login
```

A login saved for `github.com` also works on its subdomains, such as `gist.github.com`. Saving a site again replaces its login.

**Two-step codes.** With `--code`, paste the key the site showed when you turned on two-step verification: the text under the QR code, or the whole `otpauth://` link. b4AI then makes the six-digit codes itself, like an authenticator app. Without it, the agent stops at the code page and asks you for the code.

## Let the agent log in

The agent opens the site's sign-in page and calls `browser_login` (`login` in `b4ai repl`). b4AI then:

1. Finds the sign-in fields on the page.
2. Checks that the page belongs to the site the login was saved for, and uses a secure connection (https). Otherwise nothing is filled in.
3. Asks you: *The AI agent wants to log in to github.com as octocat with the saved login. Allow it?*
4. Types the username, the password and, if you saved the key, the one-time code. It handles sign-ins split over several pages (email first, then the password, then the code).
5. Tells the agent only what happened: logged in, or the password wasn't accepted, or a code is needed.

The password never appears in what the agent reads: password fields show `•••`, and the activity log records only that a login happened.

## Choose which logins an agent may use

By default an agent may use every saved login, and you approve each time. To limit it, list the sites in the [policy file](/policy/):

```toml
[logins]
allow = ["github.com", "shop.example"]   # or [] for none
```

Or per AI app, on the command line: `b4ai mcp --use-login github.com`. Give each agent its own policy file (`--policy`) to give each one different logins.

## Where the logins are kept

- In one file, `~/.local/share/b4ai/vault/vault.json`, encrypted with XChaCha20-Poly1305.
- Its key is in your system's keychain: the macOS Keychain, Windows Credential Manager, or the Secret Service on Linux (GNOME Keyring, KWallet).
- Where there is no keychain (a server, for example), the logins are locked with a passphrase instead. AI apps can't type one, so set `B4AI_VAULT_PASSPHRASE` in the app's settings for b4ai:

```json
{
  "mcpServers": {
    "b4ai": { "command": "b4ai", "args": ["mcp"], "env": { "B4AI_VAULT_PASSPHRASE": "..." } }
  }
}
```

The vault is opened for each login and wiped from memory afterwards. There is no command that shows a saved password.

## Coming next

:::caution[Not built yet]
These parts are planned. None of them is available today.
:::

- **An email address for the agent**, for signing up to sites and receiving verification codes, without handing over your own inbox.
- **A verifiable identity** (the Web Bot Auth standard), so sites can check that a visit comes from an accountable agent and not an anonymous scraper.
- **A separate process for secrets**, so saved passwords and wallet keys live apart from the browser.
