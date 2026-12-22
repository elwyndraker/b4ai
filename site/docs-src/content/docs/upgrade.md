---
title: Upgrade b4AI
description: Update b4AI and its MCP server, including installations pinned to an older version.
---

If you installed b4AI with uv, run this in PowerShell on Windows or a terminal on macOS or Linux.

```sh
uv tool install b4ai@latest
```

This updates both the command-line tool and the built-in MCP server. It also works when `uv tool upgrade b4ai` says “Nothing to upgrade” because your installation is pinned to a specific version.

## Check the version

```sh
b4ai --version
```

Restart your [AI app](/mcp/) so it starts the updated MCP server.

## Troubleshooting

From 0.1.5 onward, uv tool installations can also run `b4ai update`. Use `b4ai doctor` to check the browser, policy, filter cache and AI app configuration. If you use the browser downloaded by b4AI, run `b4ai install-browser` to refresh it separately.

## Other installation methods

- **pipx** users can run `pipx upgrade b4ai`.
- **pip** users should activate the virtual environment where you installed b4AI and run `python -m pip install --upgrade b4ai`.
