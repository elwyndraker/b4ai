# Contributing to b4AI

Thanks for helping. Bug reports, ideas and pull requests are all welcome.

## Reporting a bug

Open an issue with what you did, what you expected and what happened instead. Include the b4AI version
(`b4ai --version`), your operating system, and the page or command if you can. For security problems, see
[SECURITY.md](SECURITY.md) instead.

## Making a change

1. For anything larger than a small fix, open an issue first so we can agree on the approach.
2. Build and test:
   ```sh
   cargo build
   cargo fmt
   cargo clippy --all-targets -- -D warnings
   cargo test                                               # includes tests in a real headless Chromium
   cd sdk/python && python -m unittest discover -s tests
   cd sdk/typescript && npm install && npm test
   ```
   The browser tests need a Chromium-family browser. Set `B4AI_CHROME` to its path if it isn't found.
3. Open a pull request that explains what changed and why. CI runs the same checks.

Keep changes focused, add tests for new behaviour, and update the docs (`site/docs-src/content/docs/`) when what users
see changes.

## Licence

By contributing, you agree that your contribution is licensed under the [Apache License 2.0](LICENSE), the same as
the rest of b4AI.
