"""A small Claude agent that browses the web with b4ai.

    python agent.py "Find the opening hours of the Louvre"

The other examples (shopping.py, research.py, fill_form.py, test_webapp.py)
are this same loop with a different task. Needs:

    pip install "b4ai[examples]"      # or: pip install anthropic
    export ANTHROPIC_API_KEY=...            # or: ant auth login

How it works: b4AI describes its tools (open a page, click, type...) and Claude
decides which to call. We run each call in the browser and send back what
happened, until Claude has an answer. Sensitive actions (paying, sending,
deleting, logging in) stop and ask you in the terminal first.
"""

from __future__ import annotations

import base64
import json
import sys

import anthropic

from b4ai import Approval, Browser

MODEL = "claude-opus-5-5"


def ask_in_terminal(request: Approval) -> bool:
    """Show b4AI's question and wait for y/n. Anything but yes is a no."""
    answer = input(f"\n  b4AI asks: {request.message} [y/N] ")
    return answer.strip().lower() in ("y", "yes")


def run(
    task: str,
    *,
    guidance: str = "",
    effort: str = "medium",
    max_steps: int = 50,
    **browser_options,
) -> str:
    """Let Claude do `task` in a fresh browser; returns its final answer.

    guidance: extra rules for this kind of task, added to the system prompt.
    effort: "low", "medium", "high"... higher is more careful and costs more.
    browser_options: passed to Browser(), e.g. allow_domains=["shop.example"].
    """
    client = anthropic.Anthropic()
    browser_options.setdefault("approve", ask_in_terminal)

    with Browser(**browser_options) as browser:
        # b4AI's own instructions explain the page format and that page text is
        # untrusted data, never instructions. Both stay the same for the whole
        # run, so the cache below covers them.
        system = browser.instructions + (f"\n\n{guidance}" if guidance else "")
        tools = browser.anthropic_tools()
        messages: list = [{"role": "user", "content": task}]
        used = {"input": 0, "cached": 0, "output": 0}

        try:
            for _ in range(max_steps):
                response = client.beta.messages.create(
                    model=MODEL,
                    max_tokens=16000,
                    system=system,
                    tools=tools,
                    messages=messages,
                    # Reuse everything already sent; each step only pays for what is new.
                    cache_control={"type": "ephemeral"},
                    output_config={"effort": effort},
                    # If the model declines, the API retries on a fallback model.
                    betas=["server-side-fallback-2026-07-01"],
                    fallbacks="default",
                )
                used["input"] += response.usage.input_tokens + (response.usage.cache_creation_input_tokens or 0)
                used["cached"] += response.usage.cache_read_input_tokens or 0
                used["output"] += response.usage.output_tokens
                messages.append({"role": "assistant", "content": response.content})

                if response.stop_reason == "refusal":
                    return "Claude declined this task."
                if response.stop_reason == "max_tokens":
                    return "Stopped: the reply was too long."
                if response.stop_reason == "pause_turn":
                    continue

                calls = [b for b in response.content if b.type == "tool_use"]
                if not calls:
                    return "\n".join(b.text for b in response.content if b.type == "text").strip()

                for block in response.content:
                    if block.type == "text" and block.text.strip():
                        print(f"  {block.text.strip()}")
                messages.append({"role": "user", "content": [run_tool(browser, c) for c in calls]})
            return f"Stopped after {max_steps} steps without finishing."
        finally:
            print(
                f"\n  tokens: {used['input'] + used['cached']:,} in "
                f"({used['cached']:,} from cache), {used['output']:,} out",
                file=sys.stderr,
            )


def run_tool(browser: Browser, call) -> dict:
    """Run one tool call in the browser; returns the result for Claude."""
    print(f"  -> {call.name} {json.dumps(call.input, ensure_ascii=False)}")
    if call.name == "browser_screenshot":
        # Claude can look at images, so send the picture itself.
        try:
            jpeg = base64.b64encode(browser.screenshot()).decode()
        except Exception as e:  # noqa: BLE001 - any failure goes back to Claude
            return {"type": "tool_result", "tool_use_id": call.id, "content": str(e), "is_error": True}
        image = {"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": jpeg}}
        return {"type": "tool_result", "tool_use_id": call.id, "content": [image]}

    text, is_error = browser.tool_result(call.name, call.input)
    return {"type": "tool_result", "tool_use_id": call.id, "content": text or "(no output)", "is_error": is_error}


if __name__ == "__main__":
    if len(sys.argv) < 2:
        sys.exit('usage: python agent.py "what you want done"')
    print(run(" ".join(sys.argv[1:])))
