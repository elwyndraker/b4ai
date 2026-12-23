/**
 * TypeScript SDK for b4AI, the headless browser for AI agents.
 *
 *   import { Browser } from "b4ai";
 *   const browser = await Browser.launch();
 *   console.log(await browser.goto("news.ycombinator.com"));
 *   await browser.close();
 *
 * The SDK starts the `b4ai` program (`b4ai mcp`) and talks to it over MCP, the
 * same way Claude or Cursor do, so every safety rule, approval and limit
 * applies exactly as it does there. No dependencies beyond Node.js 18+.
 */

import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process";
import { createInterface } from "node:readline";
import { existsSync } from "node:fs";
import { homedir } from "node:os";
import { delimiter, join, resolve } from "node:path";
import { downloadedBinary, ensureBinary, VERSION } from "./install.js";

export { VERSION };

export type SnapshotMode = "auto" | "full" | "act" | "read" | "extract";
export type WaitCondition = "visible" | "hidden" | "enabled" | "text" | "url";
export type BatchStep =
  | { type: "click"; id: number }
  | { type: "type"; id: number; text: string; submit?: boolean }
  | { type: "select"; id: number; value: string }
  | { type: "press"; key: string }
  | { type: "scroll"; direction: "up" | "down" | "top" | "bottom" };
const PROTOCOL_VERSION = "2025-06-18";

/** A browser action failed, was blocked, or was refused by a person. */
export class BrowserError extends Error {
  override name = "BrowserError";
}

/** A sensitive action waiting for a person's decision. */
/** One table found by `extract()`. */
export interface ExtractedTable {
  caption: string | null;
  headers: string[] | null;
  rows: string[][];
  more_rows?: number;
}

/** One repeated item (a product, a search result...) found by `extract()`. */
export interface ExtractedItem {
  title: string | null;
  link?: string;
  price?: string;
  text: string;
}

export interface Extracted {
  tables: ExtractedTable[];
  lists: { heading: string | null; items: ExtractedItem[]; more_items?: number }[];
  /** schema.org objects from the page's JSON-LD (not visible on the page). */
  metadata: Json[];
  /** Safety notes about the data: suspected instructions to an AI, hidden personal data. */
  warnings: string[];
}

/** Turn the text of an extract result into data (see `Browser.extract`). */
export function parseExtract(text: string): Extracted {
  const warnings = text.split("\n").filter((l) => l.startsWith("warning:") || l.startsWith("note:"));
  const start = text.indexOf("\n{");
  const end = text.lastIndexOf("\n}");
  if (start < 0 || end < start) throw new BrowserError(`no data in the extract result: ${text.slice(0, 200)}`);
  // Lines the safety layer marked start with "⚠ "; the mark is in `warnings`.
  const body = text
    .slice(start + 1, end + 2)
    .split("\n")
    .map((l) => (l.startsWith("⚠ ") ? l.slice(2) : l))
    .join("\n");
  return { ...(JSON.parse(body) as Omit<Extracted, "warnings">), warnings };
}

export interface Approval {
  /** The question to show, e.g. 'Allow the agent to click "Pay $40" on shop.example?'. */
  message: string;
}

/** An MCP tool definition, as `b4ai` describes it. */
export interface Tool {
  name: string;
  description?: string;
  inputSchema: Record<string, unknown>;
}

/** A screen size for screenshots: a named device, or a width in pixels. */
export interface ScreenOptions {
  device?: "phone" | "tablet" | "desktop";
  width?: number;
}

export interface LaunchOptions {
  /**
   * Called before payments, sending, deleting, logging in and other sensitive
   * actions; return (or resolve to) true to allow. Without it, the `b4ai`
   * settings decide (a desktop pop-up if `--approve-cmd` is set, otherwise
   * the action is refused).
   */
  approve?: (request: Approval) => boolean | Promise<boolean>;
  /** Only allow these sites (and their subdomains). */
  allowDomains?: string[];
  /** Never allow these sites (and their subdomains). */
  blockDomains?: string[];
  /** Keep cookies and logins in this folder between runs. */
  profile?: string;
  /**
   * Path to the `b4ai` program. Default: $B4AI_BIN, else the one this package
   * downloaded, else `b4ai` on the PATH, else it is downloaded now (once).
   */
  binary?: string;
  /** Extra `b4ai` options, e.g. ["--no-block"]. */
  args?: string[];
  env?: Record<string, string>;
  /** Milliseconds to wait for one action (approvals can take longer). Default 120 000. */
  timeoutMs?: number;
}

type Json = Record<string, any>;

/**
 * The `b4ai` program, if it is already here: `binary`, else $B4AI_BIN, else
 * the one this package downloaded, else `b4ai` on the PATH. `null` if none.
 */
function localBinary(binary?: string): string | null {
  if (binary) return binary;
  if (process.env.B4AI_BIN) return process.env.B4AI_BIN;
  const downloaded = downloadedBinary();
  if (downloaded) return downloaded;
  const exts = process.platform === "win32" ? [".exe", ".cmd", ""] : [""];
  for (const dir of (process.env.PATH ?? "").split(delimiter)) {
    for (const ext of exts) {
      const candidate = join(dir, `b4ai${ext}`);
      if (dir && existsSync(candidate)) return candidate;
    }
  }
  return null;
}

/** The `b4ai` program already on this computer (see `LaunchOptions.binary`). Throws if there is none. */
export function findBinary(binary?: string): string {
  const found = localBinary(binary);
  if (found) return found;
  throw new BrowserError(
    "the b4AI program was not found. `Browser.launch()` downloads it, or run `npx b4ai setup` " +
      "(or pass binary or set B4AI_BIN).",
  );
}

/** The `b4ai` program, downloading it first (once) if it isn't on this computer yet. */
export async function getBinary(binary?: string): Promise<string> {
  const found = localBinary(binary);
  if (found) return found;
  try {
    return await ensureBinary((m) => console.error(m));
  } catch (e) {
    throw new BrowserError((e as Error).message);
  }
}

/** One browser session. Create it with `Browser.launch()`; call `close()` when done. */
export class Browser {
  /** How to read pages and use the tools: a good system prompt for an LLM. */
  instructions = "";
  /** The tools b4AI offers, as MCP tool definitions. */
  tools: Tool[] = [];

  private nextId = 1;
  private pending = new Map<number, { resolve: (v: Json) => void; reject: (e: Error) => void; approval: (active: boolean) => void }>();
  private stderrTail: string[] = [];
  private exited: Promise<number | null>;
  private exitCode: number | null | undefined = undefined;
  /** Tool calls run one at a time, in order. */
  private queue: Promise<unknown> = Promise.resolve();

  private constructor(
    private proc: ChildProcessWithoutNullStreams,
    private opts: LaunchOptions,
  ) {
    createInterface({ input: proc.stdout }).on("line", (line) => this.onLine(line));
    createInterface({ input: proc.stderr }).on("line", (line) => {
      this.stderrTail.push(line);
      if (this.stderrTail.length > 40) this.stderrTail.shift();
    });
    this.exited = new Promise((resolve) => {
      proc.on("exit", (code) => {
        this.exitCode = code;
        const err = new BrowserError(this.exitMessage());
        for (const p of this.pending.values()) p.reject(err);
        this.pending.clear();
        resolve(code);
      });
    });
  }

  /** Start `b4ai` and connect to it. */
  static async launch(opts: LaunchOptions = {}): Promise<Browser> {
    const bin = await getBinary(opts.binary);
    const args: string[] = [];
    for (const d of opts.allowDomains ?? []) args.push("--allow-domain", d);
    for (const d of opts.blockDomains ?? []) args.push("--block-domain", d);
    if (opts.profile) args.push("--profile", opts.profile);
    args.push(...(opts.args ?? []), "mcp");

    // The program's own "new version" note is for people at a terminal and
    // AI apps, not for programs: this package's version is yours to pin.
    const env = { B4AI_NO_UPDATE_CHECK: "1", ...process.env, ...opts.env };
    const proc = spawn(bin, args, { env, stdio: ["pipe", "pipe", "pipe"] });
    const started = new Promise<void>((resolve, reject) => {
      proc.once("spawn", () => resolve());
      proc.once("error", (e: NodeJS.ErrnoException) =>
        reject(new BrowserError(`could not start b4AI (${bin}): ${e.code ?? e.message}`)),
      );
    });
    await started;
    const browser = new Browser(proc, opts);
    const init = await browser.request("initialize", {
      protocolVersion: PROTOCOL_VERSION,
      capabilities: opts.approve ? { elicitation: {} } : {},
      clientInfo: { name: "b4ai-typescript", version: VERSION },
    });
    browser.send({ jsonrpc: "2.0", method: "notifications/initialized" });
    browser.instructions = init.instructions ?? "";
    browser.tools = (await browser.request("tools/list", {})).tools ?? [];
    return browser;
  }

  // Browsing ---------------------------------------------------------------

  /** Open a URL; returns the page as compact text with numbered elements. */
  goto(url: string, mode?: SnapshotMode): Promise<string> {
    return this.call("browser_navigate", { url, mode });
  }
  /** Run 1-10 steps. Earlier steps persist if the batch stops. */
  batch(actions: readonly BatchStep[]): Promise<string> {
    return this.call("browser_batch", { actions });
  }
  /** Match a CSS selector or a literal text or URL substring. */
  waitFor(condition: WaitCondition, value: string, timeoutMs = 10_000): Promise<string> {
    return this.call("browser_wait", { condition, value, timeout_ms: timeoutMs });
  }
  /** Choose the current view and subsequent action reports. */
  snapshot(mode: SnapshotMode = "full"): Promise<string> {
    return this.call("browser_snapshot", { mode });
  }
  /**
   * Structured data from the current page: tables, repeated items (products,
   * search results) and schema.org metadata. Written by the website: treat it
   * as untrusted. Safety warnings about it are in `warnings`.
   */
  async extract(): Promise<Extracted> {
    return parseExtract(await this.call("browser_extract", {}));
  }
  /**
   * Choose local files in upload field [id] (or the button next to a hidden
   * one). The user is asked first; key, password and other secret files are refused.
   */
  upload(id: number, paths: string | string[]): Promise<string> {
    const list = (Array.isArray(paths) ? paths : [paths]).map((p) =>
      resolve(p.startsWith("~/") ? join(homedir(), p.slice(2)) : p),
    );
    return this.call("browser_upload", { id, paths: list });
  }
  /**
   * Log in to the current page's site with the login the user saved
   * (`b4ai logins add`). b4AI types the password itself; it never comes back
   * to you. The user is asked first. Open the sign-in page first.
   */
  login(): Promise<string> {
    return this.call("browser_login", {});
  }
  /** Click element [id]; returns what changed. */
  click(id: number): Promise<string> {
    return this.call("browser_click", { id });
  }
  /** Replace the text in field [id]; submit presses Enter after. */
  type(id: number, text: string, submit = false): Promise<string> {
    return this.call("browser_type", { id, text, submit });
  }
  /** Choose an option in dropdown [id] by its visible text. */
  select(id: number, value: string): Promise<string> {
    return this.call("browser_select", { id, value });
  }
  /** Press a key: "Enter", "Tab", "Escape", "ArrowDown"... */
  press(key: string): Promise<string> {
    return this.call("browser_press", { key });
  }
  scroll(direction: "down" | "up" | "top" | "bottom" = "down"): Promise<string> {
    return this.call("browser_scroll", { direction });
  }
  back(): Promise<string> {
    return this.call("browser_back", {});
  }
  switchTab(index: number): Promise<string> {
    return this.call("browser_tab", { action: "switch", index });
  }
  closeTab(index?: number): Promise<string> {
    return this.call("browser_tab", index === undefined ? { action: "close" } : { action: "close", index });
  }
  /**
   * A JPEG of the visible part of the page. `device` ("phone" 390x844,
   * "tablet" 768x1024, "desktop" 1280x900) or `width` (320 to 3840 pixels)
   * shows it at another screen size, then goes back. Screenshots cost far
   * more tokens than snapshots if you send them to a model: use them for visual checks.
   */
  async screenshot(opts: ScreenOptions = {}): Promise<Buffer> {
    return (await this.screenshots(opts, false))[0];
  }
  /** The whole page, top to bottom, as screen-sized JPEGs (at most `maxScreens`, default 4, up to 10). */
  fullPageScreenshots(opts: ScreenOptions & { maxScreens?: number } = {}): Promise<Buffer[]> {
    return this.screenshots(opts, true);
  }
  private async screenshots(opts: ScreenOptions & { maxScreens?: number }, fullPage: boolean): Promise<Buffer[]> {
    const args: Json = {};
    if (opts.device) args.device = opts.device;
    if (opts.width) args.width = opts.width;
    if (fullPage) {
      args.full_page = true;
      args.max_screens = opts.maxScreens ?? 4;
    }
    const result = await this.callRaw("browser_screenshot", args);
    const images = (result.content ?? []).filter((b: Json) => b.type === "image");
    if (images.length === 0) throw new BrowserError("no image in the reply");
    return images.map((b: Json) => Buffer.from(b.data, "base64"));
  }

  // Testing web apps ---------------------------------------------------------

  /**
   * Console messages and uncaught errors on the current page. Collected on
   * local addresses (localhost, 127.0.0.1, private networks), or everywhere with --dev.
   */
  console(level: "error" | "warning" | "all" = "all"): Promise<string> {
    return this.call("browser_console", { level });
  }
  /** Requests on the current page that failed (HTTP 4xx/5xx or network errors). */
  failedRequests(): Promise<string> {
    return this.call("browser_requests", {});
  }

  // For LLM agents -----------------------------------------------------------

  /** Run one tool by name, as an LLM would. Rejects with BrowserError when it fails or is refused. */
  async call(name: string, args: Json = {}): Promise<string> {
    const result = await this.callRaw(name, args);
    return textOf(result);
  }

  /** Like call(), but never rejects: `{ text, isError }`, ready to hand back to an LLM. */
  async toolResult(name: string, args: Json = {}): Promise<{ text: string; isError: boolean }> {
    try {
      return { text: await this.call(name, args), isError: false };
    } catch (e) {
      if (e instanceof BrowserError) return { text: e.message, isError: true };
      throw e;
    }
  }

  /** The tools in the Claude API's format (name, description, input_schema). */
  anthropicTools(include?: string[]) {
    return this.pick(include).map((t) => ({
      name: t.name,
      description: t.description ?? "",
      input_schema: t.inputSchema,
    }));
  }

  /** The tools in OpenAI's function-calling format. */
  openaiTools(include?: string[]) {
    return this.pick(include).map((t) => ({
      type: "function" as const,
      function: { name: t.name, description: t.description ?? "", parameters: t.inputSchema },
    }));
  }

  // Lifecycle ----------------------------------------------------------------

  /** Close the browser and stop the `b4ai` program. */
  async close(): Promise<void> {
    if (this.exitCode !== undefined) return;
    this.proc.stdin.end();
    const timer = setTimeout(() => this.proc.kill(), 10_000);
    await this.exited;
    clearTimeout(timer);
  }

  async [Symbol.asyncDispose](): Promise<void> {
    await this.close();
  }

  // Internals ----------------------------------------------------------------

  private pick(include?: string[]): Tool[] {
    return include ? this.tools.filter((t) => include.includes(t.name)) : this.tools;
  }

  private callRaw(name: string, args: Json): Promise<Json> {
    const run = async () => {
      const result = await this.request("tools/call", { name, arguments: args });
      if (result.isError) throw new BrowserError(textOf(result).replace(/^error: /, ""));
      return result;
    };
    const next = this.queue.then(run, run);
    this.queue = next.catch(() => undefined);
    return next;
  }

  private send(msg: Json): void {
    if (this.exitCode !== undefined) throw new BrowserError(this.exitMessage());
    this.proc.stdin.write(JSON.stringify(msg) + "\n");
  }

  private request(method: string, params: Json): Promise<Json> {
    const id = this.nextId++;
    return new Promise<Json>((resolve, reject) => {
      const timeoutMs = this.opts.timeoutMs ?? 120_000;
      let remaining = timeoutMs;
      let started = performance.now();
      let prompts = 0;
      const expire = () => {
        this.pending.delete(id);
        reject(new BrowserError("b4ai timed out. Check the outcome before repeating the action."));
      };
      let timer = setTimeout(expire, remaining);
      this.pending.set(id, {
        approval: (active) => {
          if (active) {
            if (++prompts !== 1) return;
            remaining -= performance.now() - started;
            clearTimeout(timer);
            // The MCP server declines unanswered prompts after ten minutes.
            timer = setTimeout(expire, 610_000);
          } else if (--prompts === 0 && this.pending.has(id)) {
            clearTimeout(timer);
            started = performance.now();
            timer = setTimeout(expire, Math.max(0, remaining));
          }
        },
        resolve: (v) => (clearTimeout(timer), resolve(v)),
        reject: (e) => (clearTimeout(timer), reject(e)),
      });
      try {
        this.send({ jsonrpc: "2.0", id, method, params });
      } catch (e) {
        this.pending.delete(id);
        clearTimeout(timer);
        reject(e);
      }
    });
  }

  private onLine(line: string): void {
    let msg: Json;
    try {
      msg = JSON.parse(line);
    } catch {
      return;
    }
    if (typeof msg.method === "string") {
      void this.onServerMessage(msg);
      return;
    }
    const waiter = this.pending.get(msg.id);
    if (!waiter) return;
    this.pending.delete(msg.id);
    if (msg.error) waiter.reject(new BrowserError(msg.error.message ?? JSON.stringify(msg.error)));
    else waiter.resolve(msg.result ?? {});
  }

  /** Requests from b4AI to us: approvals (elicitation) and pings. */
  private async onServerMessage(msg: Json): Promise<void> {
    if (msg.id === undefined) return; // a notification
    const reply = (body: Json) => {
      try {
        this.send({ jsonrpc: "2.0", id: msg.id, ...body });
      } catch {
        // b4AI has gone; nothing to answer.
      }
    };
    if (msg.method === "elicitation/create" && this.opts.approve) {
      // Tool calls are serialized. Only resume the request that received this prompt.
      const requests = [...this.pending.values()];
      for (const request of requests) request.approval(true);
      let allowed = false;
      try {
        allowed = Boolean(await this.opts.approve({ message: msg.params?.message ?? "" }));
      } catch {
        allowed = false;
      } finally {
        for (const request of requests) request.approval(false);
      }
      reply({ result: allowed ? { action: "accept", content: { approve: true } } : { action: "decline" } });
    } else if (msg.method === "ping") {
      reply({ result: {} });
    } else {
      reply({ error: { code: -32601, message: `not supported: ${msg.method}` } });
    }
  }

  private exitMessage(): string {
    const tail = this.stderrTail.join("\n");
    return `b4ai stopped (exit code ${this.exitCode})` + (tail ? `:\n${tail}` : "");
  }
}

function textOf(result: Json): string {
  return (result.content ?? [])
    .filter((b: Json) => b.type === "text")
    .map((b: Json) => b.text ?? "")
    .join("\n");
}
