/**
 * Web-app testing: click through your local app and report what is broken.
 *
 *   node examples/test-webapp.ts                      # http://localhost:3000
 *   node examples/test-webapp.ts http://localhost:5173 "sign up, then create a project"
 *
 * On local addresses b4AI also records console errors and failed network
 * requests, which the agent reads with browser_console and browser_requests.
 * It finishes with a bug report: what it did, what went wrong, and how to
 * reproduce it.
 */

import { run } from "./agent.ts";

const url = process.argv[2] ?? "http://localhost:3000";
const flow = process.argv[3] ?? "the main features a new user would try";

const GUIDANCE = `You are a QA tester for a web app under development.
- Explore the app like a new user. Try normal input and a few edge cases (empty, very long, wrong format).
- After each important step, check browser_console (level "error") and browser_requests.
- Take a screenshot when something looks visually wrong.
- Do not delete data or change account settings.
- Finish with a bug report in Markdown. For each problem: a title, steps to reproduce,
  what happened (quote console errors and failed requests exactly), and what you expected.
  If you found nothing wrong, say what you tested.`;

console.log(await run(`Test the web app at ${url}. Focus on: ${flow}.`, { guidance: GUIDANCE, effort: "high" }));
