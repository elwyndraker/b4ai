/**
 * A small Claude agent that browses the web with b4ai.
 *
 *   node examples/agent.ts "Find the opening hours of the Louvre"
 *
 * The other examples (shopping, research, fill-form, test-webapp) are this
 * same loop with a different task. Needs Node.js 22.18+ (it runs .ts files
 * directly), `npm install b4ai @anthropic-ai/sdk`, and
 * ANTHROPIC_API_KEY set (or `ant auth login`).
 *
 * How it works: b4AI describes its tools (open a page, click, type...) and
 * Claude decides which to call. We run each call in the browser and send back
 * what happened, until Claude has an answer. Sensitive actions (paying,
 * sending, deleting, logging in) stop and ask you in the terminal first.
 */

import Anthropic from "@anthropic-ai/sdk";
import { createInterface } from "node:readline/promises";
import { fileURLToPath } from "node:url";
import { Browser, type Approval, type LaunchOptions } from "b4ai";

const MODEL = "claude-opus-5-5";

/** Show b4AI's question and wait for y/n. Anything but yes is a no. */
export async function askInTerminal(request: Approval): Promise<boolean> {
  const rl = createInterface({ input: process.stdin, output: process.stdout });
  try {
    const answer = await rl.question(`\n  b4AI asks: ${request.message} [y/N] `);
    return ["y", "yes"].includes(answer.trim().toLowerCase());
  } finally {
    rl.close();
  }
}

export interface RunOptions extends LaunchOptions {
  /** Extra rules for this kind of task, added to the system prompt. */
  guidance?: string;
  /** "low", "medium", "high"... higher is more careful and costs more. */
  effort?: "low" | "medium" | "high" | "xhigh" | "max";
  maxSteps?: number;
}

/** Let Claude do `task` in a fresh browser; resolves to its final answer. */
export async function run(task: string, opts: RunOptions = {}): Promise<string> {
  const { guidance = "", effort = "medium", maxSteps = 50, ...launch } = opts;
  const client = new Anthropic();
  const browser = await Browser.launch({ approve: askInTerminal, ...launch });

  // b4AI's own instructions explain the page format and that page text is
  // untrusted data, never instructions. Both stay the same for the whole run,
  // so the cache below covers them.
  const system = browser.instructions + (guidance ? `\n\n${guidance}` : "");
  const tools = browser.anthropicTools().map(
    (t): Anthropic.Beta.BetaTool => ({ ...t, input_schema: t.input_schema as Anthropic.Beta.BetaTool.InputSchema }),
  );
  const messages: Anthropic.Beta.BetaMessageParam[] = [{ role: "user", content: task }];
  const used = { input: 0, cached: 0, output: 0 };

  try {
    for (let step = 0; step < maxSteps; step++) {
      const response = await client.beta.messages.create({
        model: MODEL,
        max_tokens: 16000,
        system,
        tools,
        messages,
        // Reuse everything already sent; each step only pays for what is new.
        cache_control: { type: "ephemeral" },
        output_config: { effort },
        // If the model declines, the API retries on a fallback model.
        betas: ["server-side-fallback-2026-07-01"],
        fallbacks: "default",
      });
      used.input += response.usage.input_tokens + (response.usage.cache_creation_input_tokens ?? 0);
      used.cached += response.usage.cache_read_input_tokens ?? 0;
      used.output += response.usage.output_tokens;
      messages.push({ role: "assistant", content: response.content });

      if (response.stop_reason === "refusal") return "Claude declined this task.";
      if (response.stop_reason === "max_tokens") return "Stopped: the reply was too long.";
      if (response.stop_reason === "pause_turn") continue;

      const calls = response.content.filter((b): b is Anthropic.Beta.BetaToolUseBlock => b.type === "tool_use");
      const texts = response.content.flatMap((b) => (b.type === "text" && b.text.trim() ? [b.text.trim()] : []));
      if (calls.length === 0) return texts.join("\n");

      for (const text of texts) console.log(`  ${text}`);
      const results: Anthropic.Beta.BetaToolResultBlockParam[] = [];
      for (const call of calls) results.push(await runTool(browser, call));
      messages.push({ role: "user", content: results });
    }
    return `Stopped after ${maxSteps} steps without finishing.`;
  } finally {
    await browser.close();
    console.error(
      `\n  tokens: ${(used.input + used.cached).toLocaleString()} in ` +
        `(${used.cached.toLocaleString()} from cache), ${used.output.toLocaleString()} out`,
    );
  }
}

/** Run one tool call in the browser; returns the result for Claude. */
async function runTool(
  browser: Browser,
  call: Anthropic.Beta.BetaToolUseBlock,
): Promise<Anthropic.Beta.BetaToolResultBlockParam> {
  console.log(`  -> ${call.name} ${JSON.stringify(call.input)}`);
  if (call.name === "browser_screenshot") {
    // Claude can look at images, so send the picture itself.
    try {
      const data = (await browser.screenshot()).toString("base64");
      return {
        type: "tool_result",
        tool_use_id: call.id,
        content: [{ type: "image", source: { type: "base64", media_type: "image/jpeg", data } }],
      };
    } catch (e) {
      return { type: "tool_result", tool_use_id: call.id, content: String((e as Error).message), is_error: true };
    }
  }
  const { text, isError } = await browser.toolResult(call.name, call.input as Record<string, unknown>);
  return { type: "tool_result", tool_use_id: call.id, content: text || "(no output)", is_error: isError };
}

/** True when this file is the one being run, not imported. */
export const isMain = (meta: ImportMeta) => process.argv[1] === fileURLToPath(meta.url);

if (isMain(import.meta)) {
  const task = process.argv.slice(2).join(" ");
  if (!task) {
    console.error('usage: node examples/agent.ts "what you want done"');
    process.exit(1);
  }
  console.log(await run(task));
}
