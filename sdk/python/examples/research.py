"""Research: answer a question from several web sources, with links.

    python research.py "What changed in the EU AI Act in 2026?"

The agent searches, reads a few sources and writes a short answer that says
where each fact came from. Pages are read in "read" mode, which keeps the
article text and drops menus and buttons, so it uses fewer tokens.
"""

import sys

from agent import run

GUIDANCE = """You are a careful researcher.
- Start from a search engine (for example https://duckduckgo.com/html/?q=...).
- Read at least three independent sources; use browser_snapshot with mode "read" for articles.
- Prefer primary sources (official sites, papers) over summaries.
- Answer in a few short paragraphs. After each claim, put the source URL in brackets.
- If sources disagree or you could not confirm something, say so."""

question = " ".join(sys.argv[1:]) or "Which three programming languages grew fastest on GitHub last year?"
print(run(question, guidance=GUIDANCE, effort="high"))
