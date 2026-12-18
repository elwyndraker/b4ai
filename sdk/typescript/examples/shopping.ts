/**
 * Shopping: find a product that fits a budget and put it in the cart.
 *
 *   node examples/shopping.ts
 *   node examples/shopping.ts "a phone under $500" https://www.demoblaze.com
 *
 * The agent compares options and adds the best one to the cart, then stops.
 * It never pays: b4AI asks you before any payment, and the instructions below
 * tell Claude to stop at checkout anyway. Only the shop's own site is allowed.
 */

import { run } from "./agent.ts";

const GUIDANCE = `You are shopping for the user.
- Compare a few options before choosing; prefer good value over the cheapest.
- Add exactly one item to the cart, then stop. Never check out or pay.
- Finish with: the item, its price, and one line on why you chose it.`;

const want = process.argv[2] ?? "a laptop under $800";
const shop = process.argv[3] ?? "https://www.demoblaze.com";

console.log(
  await run(`On ${shop}, find ${want} and add the best one to the cart.`, {
    guidance: GUIDANCE,
    allowDomains: [new URL(shop).hostname],
  }),
);
