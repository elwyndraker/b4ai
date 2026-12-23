// End-to-end tests: the SDK drives the real `b4ai` program and a real browser.
// Run: npm test. Uses $B4AI_BIN, else target/release/b4ai or target/debug/b4ai in
// this repository; skipped when neither is built.

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, normalize } from "node:path";
import { fileURLToPath } from "node:url";

import { Browser, BrowserError } from "../dist/index.js";

const repo = join(dirname(fileURLToPath(import.meta.url)), "../../..");
const fixtures = join(repo, "tests/fixtures");
const bin =
  process.env.B4AI_BIN ??
  ["release", "debug"].map((b) => join(repo, "target", b, "b4ai")).find((p) => existsSync(p));
const skip = bin ? false : "b4ai is not built (cargo build --release) and B4AI_BIN is not set";

let server;
let base;
let tmp;
let env;

before(async () => {
  server = createServer((req, res) => {
    const file = normalize(join(fixtures, new URL(req.url, "http://x").pathname));
    if (!file.startsWith(fixtures) || !existsSync(file)) {
      res.writeHead(404).end();
      return;
    }
    res.writeHead(200, { "content-type": "text/html; charset=utf-8" }).end(readFileSync(file));
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  base = `http://127.0.0.1:${server.address().port}`;
  // Keep the user's own policy, log and wallet out of the tests.
  tmp = mkdtempSync(join(tmpdir(), "b4ai-sdk-"));
  env = { B4AI_CONFIG_DIR: tmp, B4AI_DATA_DIR: tmp };
});

after(() => {
  server?.close();
  if (tmp) rmSync(tmp, { recursive: true, force: true });
});

const launch = (opts = {}) =>
  Browser.launch({ binary: bin, env, args: ["--no-log", "--no-wallet", "--no-block"], ...opts });

test("browse and act", { skip }, async () => {
  const b = await launch();
  try {
    const page = await b.goto(`${base}/shop.html`);
    assert.match(page, /\[1\] button Add to cart/);
    assert.match(page, /<untrusted_page_content>/);
    const out = await b.click(1);
    assert.match(out, /Cart: 1 items/);
    assert.doesNotMatch(out, /Place order/, "after an action only the changes come back");
    const act = await b.snapshot("act");
    assert.match(act, /## Checkout/);
    assert.doesNotMatch(act, /Welcome to the shop/);
    const jpeg = await b.screenshot();
    assert.equal(jpeg[0], 0xff);
    assert.equal(jpeg[1], 0xd8);
    assert.equal((await b.screenshot({ device: "phone" }))[0], 0xff);
    const pages = await b.fullPageScreenshots({ width: 500, maxScreens: 2 });
    assert.ok(pages.length >= 1 && pages.length <= 2 && pages.every((p) => p[0] === 0xff));
    await assert.rejects(b.click(999), (e) => e instanceof BrowserError && /no longer on the page/.test(e.message));
  } finally {
    await b.close();
  }
});

test("auto views, guarded batches and targeted waits", { skip }, async () => {
  const b = await launch();
  try {
    assert.match(await b.goto(`${base}/steps.html`, "auto"), /auto: act/);
    assert.match(await b.batch([{ type: "type", id: 1, text: "Iris" }, { type: "click", id: 2 }]), /batch completed 2 steps/);
    await b.waitFor("enabled", "#next");
    await b.waitFor("text", "Hello Iris");
    await assert.rejects(b.waitFor("url", "missing", 150), /timed out/);
    await assert.rejects(b.batch([{ type: "click", id: 4 }, { type: "invalid" }]), /invalid batch step 2/);
    assert.doesNotMatch(await b.snapshot(), /#new/);
    await assert.rejects(b.batch([]), /1 to 10/);
    assert.match(await b.goto(`${base}/extract.html`, "auto"), /auto: extract/);
  } finally {
    await b.close();
  }
});

test("approval time is separate from the action timeout", { skip }, async () => {
  const b = await launch({
    approve: async () => {
      await new Promise((resolve) => setTimeout(resolve, 800));
      return false;
    },
  });
  try {
    await b.goto(`${base}/safety.html`);
    b.opts.timeoutMs = 500;
    await assert.rejects(b.click(4), /the user said no/);
  } finally {
    await b.close();
  }
});

test("approvals reach the callback", { skip }, async () => {
  const asked = [];
  const b = await launch({
    // Allow the password, refuse the deletion; answer asynchronously.
    approve: async ({ message }) => {
      asked.push(message);
      await new Promise((r) => setTimeout(r, 50));
      return message.includes("password");
    },
  });
  try {
    const page = await b.goto(`${base}/safety.html`);
    assert.match(page, /\[card ••••4242\]/);
    assert.doesNotMatch(page, /4242 4242/);
    await assert.rejects(b.click(4), /the user said no/);
    assert.match(await b.type(2, "hunter2"), /approved by the user/);
  } finally {
    await b.close();
  }
  assert.ok(asked.some((q) => q.includes("Delete account")), asked.join("\n"));
  assert.ok(!asked.some((q) => q.includes("hunter2")), "typed secrets never appear in questions");
});

test("without an approver, sensitive actions are refused", { skip }, async () => {
  const b = await launch();
  try {
    await b.goto(`${base}/safety.html`);
    const r = await b.toolResult("browser_click", { id: 4 });
    assert.equal(r.isError, true);
    assert.match(r.text, /needs a person's approval/);
  } finally {
    await b.close();
  }
});

test("domain rules", { skip }, async () => {
  const b = await launch({ allowDomains: ["127.0.0.1"] });
  try {
    await b.goto(`${base}/safety.html`);
    await assert.rejects(b.goto("https://example.com"), /not on the allowed list/);
  } finally {
    await b.close();
  }
});

test("extract and upload", { skip }, async () => {
  const b = await launch({ approve: async () => true });
  const dir = mkdtempSync(join(tmpdir(), "b4ai-sdk-upload-"));
  try {
    await b.goto(`${base}/extract.html`);
    const data = await b.extract();
    assert.deepEqual(data.tables[0].headers, ["Country", "Days", "Price"]);
    assert.deepEqual(data.lists[0].items.map((i) => i.title), ["Trail Shoe", "Road Racer", "Easy Jogger"]);
    assert.equal(data.metadata[0].name, "Trail Shoe");
    await b.goto(`${base}/upload.html`);
    const cv = join(dir, "cv.txt");
    writeFileSync(cv, "hello");
    assert.match(await b.upload(1, cv), /chosen: cv\.txt \(5 bytes\)/);
    const key = join(dir, "id_ed25519");
    writeFileSync(key, "secret");
    await assert.rejects(b.upload(1, key), (e) => e instanceof BrowserError && /never uploads it/.test(e.message));
  } finally {
    await b.close();
    rmSync(dir, { recursive: true, force: true });
  }
});

test("testing web apps", { skip }, async () => {
  const b = await launch();
  try {
    assert.match(await b.goto(`${base}/devapp.html`), /the page reported/);
    const errors = await b.console("error");
    assert.match(errors, /Uncaught ReferenceError/);
    assert.doesNotMatch(errors, /app started/);
    assert.match(await b.failedRequests(), /\/api\/user/);
  } finally {
    await b.close();
  }
});

test("tool definitions for LLMs, and calls run in order", { skip }, async () => {
  const b = await launch();
  try {
    assert.match(b.instructions, /untrusted_page_content/);
    assert.ok(b.anthropicTools().some((t) => t.name === "browser_navigate"));
    const [click] = b.anthropicTools(["browser_click"]);
    assert.deepEqual(click.input_schema.required, ["id"]);
    const [fn] = b.openaiTools(["browser_click"]);
    assert.deepEqual(fn.function.parameters.required, ["id"]);
    const r = await b.toolResult("no_such_tool");
    assert.equal(r.isError, true);
    assert.match(r.text, /unknown tool/);
    // Started together, they still run one after another.
    const [page, after] = await Promise.all([b.goto(`${base}/shop.html`), b.click(1)]);
    assert.match(page, /Add to cart/);
    assert.match(after, /Cart: 1 items/);
  } finally {
    await b.close();
  }
});

test("a missing program is explained", async () => {
  await assert.rejects(Browser.launch({ binary: "/nonexistent/b4ai" }), /could not start b4AI \(\/nonexistent\/b4ai\): ENOENT/);
});
