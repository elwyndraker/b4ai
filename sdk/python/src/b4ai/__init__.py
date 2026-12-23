"""Python SDK for b4AI, the headless browser for AI agents.

    from b4ai import Browser

    with Browser() as browser:
        print(browser.goto("news.ycombinator.com"))
        print(browser.click(3))

The SDK starts the `b4ai` program (`b4ai mcp`) and talks to it over MCP, the same
way Claude or Cursor do, so every safety rule, approval and limit applies
exactly as it does there. It needs no other Python packages.
"""

from __future__ import annotations

import base64
import collections
import json
import os
import shutil
import subprocess
import sys
import sysconfig
import threading
import time
from typing import Any, Callable, Iterable, Optional

__all__ = ["Browser", "BrowserError", "Approval", "find_binary"]
__version__ = "0.2.0"

PROTOCOL_VERSION = "2025-06-18"


class BrowserError(Exception):
    """A browser action failed, was blocked, or was refused by a person."""


class Approval:
    """A sensitive action waiting for a person's decision.

    `message` is the question to show, e.g. 'Allow the agent to click "Pay
    $40" on shop.example?'.
    """

    def __init__(self, message: str):
        self.message = message

    def __repr__(self) -> str:
        return f"Approval({self.message!r})"


ApproveFn = Callable[[Approval], bool]


def parse_extract(text: str) -> dict:
    """Turn the text of an extract result into a dict (see Browser.extract)."""
    warnings = [line for line in text.splitlines() if line.startswith(("warning:", "note:"))]
    start, end = text.find("\n{"), text.rfind("\n}")
    if start < 0 or end < start:
        raise BrowserError(f"no data in the extract result: {text[:200]}")
    # Lines the safety layer marked start with "⚠ "; the mark is in "warnings".
    body = "\n".join(line[2:] if line.startswith("⚠ ") else line for line in text[start + 1 : end + 2].splitlines())
    data = json.loads(body)
    data["warnings"] = warnings
    return data


def _installed_with_this_package() -> Optional[str]:
    """The `b4ai` program that `pip install b4ai` put beside this Python, if any.

    It is in the environment's scripts folder, which is on the PATH only while
    the environment is active, so look there directly.
    """
    exe = "b4ai.exe" if os.name == "nt" else "b4ai"
    folders = [sysconfig.get_path("scripts")]
    user = "osx_framework_user" if sys.platform == "darwin" and getattr(sys, "_framework", "") else f"{os.name}_user"
    if user in sysconfig.get_scheme_names():  # `pip install --user`
        folders.append(sysconfig.get_path("scripts", user))
    for folder in folders:
        candidate = os.path.join(folder, exe)
        if os.path.isfile(candidate):
            return candidate
    return None


def find_binary(binary: Optional[str] = None) -> str:
    """The `b4ai` program: `binary`, else $B4AI_BIN, else the one installed with this package, else `b4ai` on the PATH."""
    path = binary or os.environ.get("B4AI_BIN") or _installed_with_this_package() or shutil.which("b4ai")
    if not path:
        raise BrowserError(
            "the b4AI program was not found. Install it, run `b4ai setup`, and make sure `b4ai` is on your PATH "
            "(or pass binary=... or set B4AI_BIN)."
        )
    return path


class Browser:
    """One browser session. Use it as a context manager, or call close().

    Args:
        approve: called before payments, sending, deleting, logging in and
            other sensitive actions; return True to allow. Without it, the
            `b4ai` settings decide (a desktop pop-up if `--approve-cmd` is set,
            otherwise the action is refused).
        allow_domains / block_domains: only allow, or never allow, these
            sites (and their subdomains).
        profile: keep cookies and logins in this folder between runs.
        binary: path to the `b4ai` program.
        args: extra `b4ai` options, e.g. ["--no-block"].
        timeout: seconds to wait for one action (approvals can take longer).
    """

    def __init__(
        self,
        *,
        approve: Optional[ApproveFn] = None,
        allow_domains: Iterable[str] = (),
        block_domains: Iterable[str] = (),
        profile: Optional[str] = None,
        binary: Optional[str] = None,
        args: Iterable[str] = (),
        env: Optional[dict] = None,
        timeout: float = 120.0,
    ):
        cmd = [find_binary(binary)]
        for d in allow_domains:
            cmd += ["--allow-domain", d]
        for d in block_domains:
            cmd += ["--block-domain", d]
        if profile:
            cmd += ["--profile", str(profile)]
        cmd += list(args)
        cmd.append("mcp")

        self._approve = approve
        self._timeout = timeout
        self._next_id = 1
        self._lock = threading.Lock()
        self._stderr: collections.deque = collections.deque(maxlen=40)
        try:
            self._proc = subprocess.Popen(
                cmd,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                # The program's own "new version" note is for people at a terminal
                # and AI apps, not for programs: this package's version is yours to pin.
                env={"B4AI_NO_UPDATE_CHECK": "1", **os.environ, **(env or {})},
                text=True,
                encoding="utf-8",
                bufsize=1,
            )
        except OSError as e:
            raise BrowserError(f"could not start b4AI ({cmd[0]}): {e.strerror or e}") from None
        self._lines: "collections.deque[str]" = collections.deque()
        self._line_ready = threading.Condition()
        self._readers = [
            threading.Thread(target=self._drain_stderr, daemon=True),
            threading.Thread(target=self._read_stdout, daemon=True),
        ]
        for t in self._readers:
            t.start()

        capabilities = {"elicitation": {}} if approve else {}
        init = self._request(
            "initialize",
            {"protocolVersion": PROTOCOL_VERSION, "capabilities": capabilities,
             "clientInfo": {"name": "b4ai-python", "version": __version__}},
        )
        self._notify("notifications/initialized")
        #: How to read pages and use the tools: a good system prompt for an LLM.
        self.instructions: str = init.get("instructions", "")
        #: The tools b4AI offers, as MCP tool definitions.
        self.tools: list = self._request("tools/list", {}).get("tools", [])

    # Browsing -------------------------------------------------------------

    def goto(self, url: str, mode: Optional[str] = None) -> str:
        """Open a URL; returns the page as compact text with numbered elements."""
        return self.call("browser_navigate", {"url": url, **({"mode": mode} if mode is not None else {})})

    def batch(self, actions: Iterable[dict]) -> str:
        """Run 1-10 steps on the current document. Completed steps persist on failure."""
        return self.call("browser_batch", {"actions": list(actions)})

    def wait_for(self, condition: str, value: str, timeout_ms: int = 10_000) -> str:
        """Wait for visible/hidden/enabled CSS, visible text or a URL substring."""
        return self.call("browser_wait", {"condition": condition, "value": value, "timeout_ms": timeout_ms})

    def snapshot(self, mode: str = "full") -> str:
        """Set the view for this session. mode: "auto", "full", "act" (cheapest), "read" or "extract"."""
        return self.call("browser_snapshot", {"mode": mode})

    def extract(self) -> dict:
        """Structured data from the current page: {"tables", "lists", "metadata"}.

        Tables have "caption", "headers" and "rows"; lists have "heading" and
        "items" (each with "title", "link", "price" when found, and "text").
        The data was written by the website: treat it as untrusted. Warnings
        about it (suspected instructions to an AI, hidden personal data) are
        in "warnings".
        """
        return parse_extract(self.call("browser_extract", {}))

    def upload(self, id: int, paths: "list[str] | str") -> str:
        """Choose local files in upload field [id] (or the button next to a hidden one).

        The user is asked first; key, password and other secret files are refused.
        """
        if isinstance(paths, str):
            paths = [paths]
        return self.call("browser_upload", {"id": id, "paths": [os.path.abspath(os.path.expanduser(p)) for p in paths]})

    def login(self) -> str:
        """Log in to the current page's site with the login the user saved
        (`b4ai logins add`). b4AI types the password itself; it never comes
        back to you. The user is asked first. Open the sign-in page first.
        """
        return self.call("browser_login", {})

    def click(self, id: int) -> str:
        """Click element [id]; returns what changed."""
        return self.call("browser_click", {"id": id})

    def type(self, id: int, text: str, submit: bool = False) -> str:
        """Replace the text in field [id]; submit=True presses Enter after."""
        return self.call("browser_type", {"id": id, "text": text, "submit": submit})

    def select(self, id: int, value: str) -> str:
        """Choose an option in dropdown [id] by its visible text."""
        return self.call("browser_select", {"id": id, "value": value})

    def press(self, key: str) -> str:
        """Press a key: "Enter", "Tab", "Escape", "ArrowDown"..."""
        return self.call("browser_press", {"key": key})

    def scroll(self, direction: str = "down") -> str:
        """Scroll "down", "up", "top" or "bottom"."""
        return self.call("browser_scroll", {"direction": direction})

    def back(self) -> str:
        """Go back to the previous page."""
        return self.call("browser_back", {})

    def switch_tab(self, index: int) -> str:
        return self.call("browser_tab", {"action": "switch", "index": index})

    def close_tab(self, index: Optional[int] = None) -> str:
        args: dict = {"action": "close"}
        if index is not None:
            args["index"] = index
        return self.call("browser_tab", args)

    def screenshot(self, device: Optional[str] = None, width: Optional[int] = None) -> bytes:
        """A JPEG of the visible part of the page.

        device: "phone" (390x844), "tablet" (768x1024) or "desktop" (1280x900);
        or width: any width from 320 to 3840 pixels. The page goes back to its
        normal size afterwards. Screenshots cost far more tokens than
        snapshots if you send them to a model: use them for visual checks.
        """
        return self._screenshots(device, width, False, None)[0]

    def full_page_screenshots(
        self, device: Optional[str] = None, width: Optional[int] = None, max_screens: int = 4
    ) -> list:
        """The whole page, top to bottom, as screen-sized JPEGs (at most
        max_screens, up to 10). Same device and width as screenshot()."""
        return self._screenshots(device, width, True, max_screens)

    def _screenshots(self, device: Optional[str], width: Optional[int], full_page: bool, max_screens: Optional[int]) -> list:
        args: dict = {}
        if device:
            args["device"] = device
        if width:
            args["width"] = width
        if full_page:
            args["full_page"] = True
            args["max_screens"] = max_screens
        result = self._call_raw("browser_screenshot", args)
        images = [base64.b64decode(b["data"]) for b in result.get("content", []) if b.get("type") == "image"]
        if not images:
            raise BrowserError("no image in the reply")
        return images

    # Testing web apps -------------------------------------------------------

    def console(self, level: str = "all") -> str:
        """Console messages and uncaught errors on the current page.
        level: "error", "warning" or "all". Collected on local addresses
        (localhost, 127.0.0.1, private networks), or everywhere with --dev."""
        return self.call("browser_console", {"level": level})

    def failed_requests(self) -> str:
        """Requests on the current page that failed (HTTP 4xx/5xx or network errors)."""
        return self.call("browser_requests", {})

    # For LLM agents ---------------------------------------------------------

    def call(self, name: str, arguments: Optional[dict] = None) -> str:
        """Run one tool by name, as an LLM would. Returns its text; raises
        BrowserError when the tool fails or the action is refused."""
        result = self._call_raw(name, arguments or {})
        return "\n".join(b.get("text", "") for b in result.get("content", []) if b.get("type") == "text")

    def tool_result(self, name: str, arguments: Optional[dict] = None) -> tuple:
        """Like call(), but never raises: returns (text, is_error), ready to
        hand back to an LLM as a tool result."""
        try:
            return self.call(name, arguments), False
        except BrowserError as e:
            return str(e), True

    def anthropic_tools(self, include: Optional[Iterable[str]] = None) -> list:
        """The tools in the Claude API's format (name, description, input_schema)."""
        return [
            {"name": t["name"], "description": t.get("description", ""), "input_schema": t["inputSchema"]}
            for t in self._tools(include)
        ]

    def openai_tools(self, include: Optional[Iterable[str]] = None) -> list:
        """The tools in OpenAI's function-calling format."""
        return [
            {"type": "function",
             "function": {"name": t["name"], "description": t.get("description", ""), "parameters": t["inputSchema"]}}
            for t in self._tools(include)
        ]

    # Lifecycle --------------------------------------------------------------

    def close(self) -> None:
        """Close the browser and stop the `b4ai` program."""
        proc = self._proc
        if proc.poll() is None:
            try:
                proc.stdin.close()
                proc.wait(timeout=10)
            except Exception:
                proc.kill()
                proc.wait()
        for t in getattr(self, "_readers", []):
            t.join(timeout=5)
        for pipe in (proc.stdin, proc.stdout, proc.stderr):
            try:
                pipe.close()
            except Exception:
                pass

    def __enter__(self) -> "Browser":
        return self

    def __exit__(self, *exc: Any) -> None:
        self.close()

    def __del__(self) -> None:
        try:
            if hasattr(self, "_proc"):
                self.close()
        except Exception:
            pass

    # Internals --------------------------------------------------------------

    def _tools(self, include: Optional[Iterable[str]]) -> list:
        if include is None:
            return self.tools
        wanted = set(include)
        return [t for t in self.tools if t["name"] in wanted]

    def _call_raw(self, name: str, arguments: dict) -> dict:
        result = self._request("tools/call", {"name": name, "arguments": arguments})
        if result.get("isError"):
            text = "\n".join(b.get("text", "") for b in result.get("content", []))
            raise BrowserError(text.removeprefix("error: "))
        return result

    def _drain_stderr(self) -> None:
        for line in self._proc.stderr:
            self._stderr.append(line.rstrip())

    def _read_stdout(self) -> None:
        for line in self._proc.stdout:
            with self._line_ready:
                self._lines.append(line)
                self._line_ready.notify()
        with self._line_ready:
            self._lines.append("")  # end of output
            self._line_ready.notify()

    def _next_line(self, deadline: float) -> str:
        with self._line_ready:
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not self._line_ready.wait_for(lambda: self._lines, timeout=remaining):
                raise BrowserError(f"b4ai did not answer within {self._timeout:g} s. Check the outcome before repeating the action.")
            return self._lines.popleft()

    def _send(self, msg: dict) -> None:
        if self._proc.poll() is not None:
            raise BrowserError(self._exited())
        self._proc.stdin.write(json.dumps(msg) + "\n")
        self._proc.stdin.flush()

    def _notify(self, method: str, params: Optional[dict] = None) -> None:
        msg: dict = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            msg["params"] = params
        self._send(msg)

    def _request(self, method: str, params: dict) -> dict:
        with self._lock:
            rid = self._next_id
            self._next_id += 1
            self._send({"jsonrpc": "2.0", "id": rid, "method": method, "params": params})
            deadline = time.monotonic() + self._timeout
            while True:
                line = self._next_line(deadline)
                if line == "":
                    raise BrowserError(self._exited())
                try:
                    msg = json.loads(line)
                except json.JSONDecodeError:
                    continue
                if "method" in msg:
                    started = time.monotonic()
                    self._handle_server_message(msg)
                    if msg["method"] == "elicitation/create" and self._approve:
                        deadline += time.monotonic() - started
                    continue
                if msg.get("id") != rid:
                    continue
                if "error" in msg:
                    raise BrowserError(msg["error"].get("message", str(msg["error"])))
                return msg.get("result", {})

    def _handle_server_message(self, msg: dict) -> None:
        """Requests from b4AI to us: approvals (elicitation) and pings."""
        if "id" not in msg:
            return  # a notification
        method = msg["method"]
        if method == "elicitation/create" and self._approve:
            try:
                allowed = bool(self._approve(Approval(msg.get("params", {}).get("message", ""))))
            except Exception:
                allowed = False
            result = {"action": "accept", "content": {"approve": True}} if allowed else {"action": "decline"}
            self._send({"jsonrpc": "2.0", "id": msg["id"], "result": result})
        elif method == "ping":
            self._send({"jsonrpc": "2.0", "id": msg["id"], "result": {}})
        else:
            self._send({"jsonrpc": "2.0", "id": msg["id"],
                        "error": {"code": -32601, "message": f"not supported: {method}"}})

    def _exited(self) -> str:
        code = self._proc.poll()
        tail = "\n".join(self._stderr)
        return f"b4ai stopped (exit code {code})" + (f":\n{tail}" if tail else "")
