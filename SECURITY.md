# Security policy

b4AI drives a real browser for AI agents, and it can hold crypto wallets that spend real money. We take security
reports seriously.

## Reporting a problem

**Please don't open a public issue for security problems.** Email **security@b4ai.xyz** instead, with:

- what the problem is and what an attacker could do with it,
- the steps or a page that shows it,
- the b4AI version (`b4ai --version`) and your operating system.

We will confirm we got your report, keep you updated while we fix it, and credit you when the fix is released, unless
you'd rather stay anonymous.

## What counts

Anything that gets around b4AI's protections, for example:

- an action that should need a person's approval (payment, sending, deleting, logging in, uploading) going through
  without one,
- a website getting around the site rules or the untrusted-content tags,
- personal data or secrets reaching the AI when they should be hidden,
- anything that signs or sends a wallet transaction past the approval step or the spending limits,
- reading or changing files the agent shouldn't reach.

The [security model](https://docs.b4ai.xyz/security-model/) explains what b4AI protects against and lists its known
limits. Known limits listed there are not new vulnerabilities, but ideas for closing them are welcome.

## Supported versions

b4AI has no release yet. Fixes go into the `main` branch.
