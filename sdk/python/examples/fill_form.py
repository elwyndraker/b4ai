"""Form filling: fill in a web form from your details.

    python fill_form.py
    python fill_form.py https://httpbin.org/forms/post details.json

The agent matches your details to the form's fields, fills them and shows you
what it entered. It does not submit unless you add --submit, and even then b4AI
asks you first, because sending a form is a sensitive action.
"""

import json
import sys

from agent import run

args = [a for a in sys.argv[1:] if a != "--submit"]
submit = "--submit" in sys.argv
form = args[0] if args else "https://httpbin.org/forms/post"
if len(args) > 1:
    with open(args[1], encoding="utf-8") as f:
        details = json.load(f)
else:
    details = {
        "name": "Sam Example",
        "phone": "555-0100",
        "email": "sam@example.com",
        "order": "a large pizza with mushrooms and onion, delivered at 19:30",
        "notes": "Please ring the bell twice.",
    }

GUIDANCE = f"""You fill in web forms for the user.
- Use only the details you were given. If a required field has no matching detail, leave it
  empty and say so; never invent personal information.
- Check each field after typing (the reply shows what changed).
- {"Submit the form when every field you can fill is filled." if submit else "Do NOT submit the form."}
- Finish with a short table: field, value entered."""

print(run(f"Fill in the form at {form} with these details:\n{json.dumps(details, indent=2)}",
          guidance=GUIDANCE))
