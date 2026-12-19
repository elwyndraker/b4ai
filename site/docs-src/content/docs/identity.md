---
title: Saved logins and agent identity
description: Let your agent log in to sites as you, without the AI ever seeing your passwords.
---

Your agent's identity is **yours to give**. You choose which of your logins it may use, and b4AI types the password itself, so it never reaches the AI.

<video controls playsinline preload="none" poster="/videos/saved-logins.jpg" width="1920" height="1080" style="width:100%;height:auto" aria-label="Video, 24 seconds: saving a login and letting the agent sign in without seeing the password">
  <source src="/videos/saved-logins.mp4" type="video/mp4" />
</video>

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

## A signed identity for your agent

Many sites, and every site behind Cloudflare, block browsers they can't identify. With a signed identity, b4AI signs each request it sends (the Web Bot Auth standard, built on HTTP Message Signatures). A site can then check that a visit comes from your agent and not an anonymous scraper. Sites that allow verified agents let it in.

The identity is **yours**: you make the key and publish its public half on a domain you control. b4AI never shares one key between its users.

<video controls playsinline preload="none" poster="/videos/signed-identity.jpg" width="1920" height="1080" style="width:100%;height:auto" aria-label="Video, 24 seconds: making a signed identity, publishing the key and checking it with Cloudflare">
  <source src="/videos/signed-identity.mp4" type="video/mp4" />
</video>

```sh
b4ai identity init https://bots.example.com   # make the key; b4AI signs every request from now on
b4ai identity directory                       # write the key directory to publish
b4ai identity check                           # does Cloudflare recognise the signature?
b4ai identity show                            # address, key id and public key
b4ai identity forget --yes                    # delete the identity and its key
```

1. **Make the key.** `b4ai identity init` takes the https address that will publish the public key, for example a subdomain of your company's site. The private key goes into your system's keychain, or into a file only you can read where there is none (`--key-file`, for servers).
2. **Publish the key directory.** `b4ai identity directory` writes `.well-known/http-message-signatures-directory` and a `_headers` file into `./b4ai-identity`. Publish that folder at your address. Cloudflare Pages and Netlify read `_headers` as they are. On other hosts, serve the directory with the content type and the two signature headers the command prints. The directory's own signature is valid for 30 days (`--days`), so run the command again and republish before then.
3. **Register it with Cloudflare.** In the Cloudflare dashboard, go to BotBase > Submission form and choose *Web Bot Auth*. Enter the full directory URL, including the `/.well-known/...` path, and link a public page that says what your agent does. Cloudflare registers organizations and businesses, not individuals. A key can take up to a day to work after approval.
4. **Check it.** `b4ai identity check` sends one signed request to Cloudflare's test address. It reports *verified*, or *well formed but not known yet* while registration is pending.

What each request carries: `Signature-Agent` (your address), `Signature-Input` and `Signature`. They cover the site's host and your address, expire after a minute, and use a fresh random value every time, so a copied signature is soon useless. Every request is signed, including images and scripts from other sites. Each one gets a signature for its own host.

**What it tells sites.** Every site you visit can see which agent is calling, and the address names you. That is the point, but turn it off for one run with `--no-identity` when you don't want it.

**What it doesn't do.** Signing doesn't get past a site that blocks all bots, or a site's own firewall rules. It lets site owners choose to let your agent in.

## Coming next

:::caution[Not built yet]
These parts are planned. None of them is available today.
:::

- **An email address for the agent**, for signing up to sites and receiving verification codes, without handing over your own inbox.
- **A b4AI identity** for people with no domain of their own, run by b4AI Cloud.
- **A separate process for secrets**, so saved passwords and wallet keys live apart from the browser.
