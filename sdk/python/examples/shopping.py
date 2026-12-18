"""Shopping: find a product that fits a budget and put it in the cart.

    python shopping.py
    python shopping.py "a phone under $500" https://www.demoblaze.com

The agent compares options and adds the best one to the cart, then stops.
It never pays: b4AI asks you before any payment, and the instructions below
tell Claude to stop at checkout anyway. Only the shop's own site is allowed.
"""

import sys
from urllib.parse import urlparse

from agent import run

GUIDANCE = """You are shopping for the user.
- Compare a few options before choosing; prefer good value over the cheapest.
- Add exactly one item to the cart, then stop. Never check out or pay.
- Finish with: the item, its price, and one line on why you chose it."""

want = sys.argv[1] if len(sys.argv) > 1 else "a laptop under $800"
shop = sys.argv[2] if len(sys.argv) > 2 else "https://www.demoblaze.com"

print(run(f"On {shop}, find {want} and add the best one to the cart.",
          guidance=GUIDANCE, allow_domains=[urlparse(shop).hostname]))
