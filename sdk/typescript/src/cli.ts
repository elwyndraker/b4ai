#!/usr/bin/env node
/**
 * The `b4ai` command of the npm package: `npx b4ai setup`, `npx b4ai mcp`...
 * Runs the real `b4ai` program ($B4AI_BIN, else the one this package
 * downloads) with the same arguments.
 *
 * It never looks on the PATH: after `npm install -g b4ai`, the `b4ai` found
 * there is this very script.
 */

import { spawn } from "node:child_process";
import { ensureBinary } from "./install.js";

let bin: string;
try {
  bin = process.env.B4AI_BIN || (await ensureBinary((m) => console.error(m)));
} catch (e) {
  console.error(`b4ai: ${(e as Error).message}`);
  process.exit(1);
}

const child = spawn(bin, process.argv.slice(2), { stdio: "inherit" });
for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"] as const) {
  process.on(signal, () => child.kill(signal));
}
child.on("error", (e) => {
  console.error(`b4ai: could not start ${bin}: ${e.message}`);
  process.exit(1);
});
child.on("exit", (code, signal) => {
  if (signal) {
    process.removeAllListeners(signal); // end the same way the program did
    process.kill(process.pid, signal);
  } else {
    process.exit(code ?? 1);
  }
});
