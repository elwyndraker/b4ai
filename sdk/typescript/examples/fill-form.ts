/**
 * Form filling: fill in a web form from your details.
 *
 *   node examples/fill-form.ts
 *   node examples/fill-form.ts https://httpbin.org/forms/post details.json
 *
 * The agent matches your details to the form's fields, fills them and shows
 * you what it entered. It does not submit unless you add --submit, and even
 * then b4AI asks you first, because sending a form is a sensitive action.
 */

import { readFileSync } from "node:fs";
import { run } from "./agent.ts";

const args = process.argv.slice(2).filter((a) => a !== "--submit");
const submit = process.argv.includes("--submit");
const form = args[0] ?? "https://httpbin.org/forms/post";
const details = args[1]
  ? JSON.parse(readFileSync(args[1], "utf8"))
  : {
      name: "Sam Example",
      phone: "555-0100",
      email: "sam@example.com",
      order: "a large pizza with mushrooms and onion, delivered at 19:30",
      notes: "Please ring the bell twice.",
    };

const GUIDANCE = `You fill in web forms for the user.
- Use only the details you were given. If a required field has no matching detail, leave it
  empty and say so; never invent personal information.
- Check each field after typing (the reply shows what changed).
- ${submit ? "Submit the form when every field you can fill is filled." : "Do NOT submit the form."}
- Finish with a short table: field, value entered.`;

console.log(
  await run(`Fill in the form at ${form} with these details:\n${JSON.stringify(details, null, 2)}`, {
    guidance: GUIDANCE,
  }),
);
