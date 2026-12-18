---
title: Agent identity (planned)
description: How you will give your agent logins, an email address and a verifiable identity.
---

:::caution[Not built yet]
This page describes planned work. None of it is available today. Until it is, an agent that logs in types the password itself, and b4AI asks you first every time.
:::

Your agent's identity is **yours to give**. b4AI won't hand out identities. It will give you the tools to share what you choose, safely, and walk you through each step.

## What you will be able to do

### 1. Save your logins in a vault

You save a site's password once, in a locked store on your computer that is tied to the operating system's keychain. When the agent needs to log in, the browser fills in the password itself. The agent only learns that it is logged in. The password never enters the AI's context.

### 2. Choose what each agent may use

For example: your shopping agent may use your shop login, but not your bank. You can change or withdraw this at any time.

### 3. Give the agent an email address (optional)

This is for signing up to sites and receiving verification codes, without handing the agent your own inbox.

### 4. Let websites verify your agent (optional)

With a signed identity (the Web Bot Auth standard), sites can check that a visit comes from an accountable agent and not an anonymous scraper. b4AI will create the signing key and keep it in the keychain.

## How setup will guide you

`b4ai setup` will gain steps such as "add your first login" and "choose which logins this agent may use", and this page will become the full guide.
