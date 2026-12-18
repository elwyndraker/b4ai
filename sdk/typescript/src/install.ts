/**
 * Gets the `b4ai` program for the npm package.
 *
 * The npm package doesn't contain the program itself (it would be one large
 * file per system). On first use it downloads the one for this system from
 * the matching GitHub release, checks it against the SHA-256 checksums that
 * were published inside this package, and keeps it in
 * `~/.cache/b4ai/bin/<version>/` (or `$B4AI_CACHE_DIR/bin/<version>/`).
 */

import { createHash } from "node:crypto";
import { chmodSync, existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { gunzipSync } from "node:zlib";

export const VERSION = "0.1.0";

const RELEASES = "https://github.com/elwyndraker/b4ai/releases/download";

/** Systems with a ready-made program, as `${process.platform}-${process.arch}`. */
export const SUPPORTED = ["linux-x64", "linux-arm64", "darwin-x64", "darwin-arm64", "win32-x64"];

const exe = process.platform === "win32" ? "b4ai.exe" : "b4ai";

/** The release file for this system, e.g. `b4ai-linux-x64.gz`. */
export function assetName(platform = process.platform, arch = process.arch): string {
  return `b4ai-${platform}-${arch}.gz`;
}

function cacheDir(): string {
  const base = process.env.B4AI_CACHE_DIR
    ? process.env.B4AI_CACHE_DIR
    : join(process.env.XDG_CACHE_HOME || join(homedir(), ".cache"), "b4ai");
  return join(base, "bin", VERSION);
}

/** The program downloaded earlier for this version, if it is there. */
export function downloadedBinary(): string | null {
  const path = join(cacheDir(), exe);
  return existsSync(path) ? path : null;
}

/** SHA-256 of each release file, written into the package when it is published. */
function checksums(): Record<string, string> | null {
  try {
    const data = JSON.parse(readFileSync(new URL("../checksums.json", import.meta.url), "utf8"));
    return data.version === VERSION ? data.files : null;
  } catch {
    return null;
  }
}

/**
 * The downloaded program, downloading it first if needed. Throws with a
 * clear message when there is no ready-made program for this system.
 */
export async function ensureBinary(log: (message: string) => void = () => {}): Promise<string> {
  const existing = downloadedBinary();
  if (existing) return existing;

  const system = `${process.platform}-${process.arch}`;
  const sums = checksums();
  const asset = assetName();
  const expected = sums?.[asset];
  if (!sums || !SUPPORTED.includes(system) || !expected) {
    throw new Error(
      sums
        ? `there is no ready-made b4ai program for ${system}. Build it with Rust: ` +
            "cargo install --locked --git https://github.com/elwyndraker/b4ai b4ai-cli (https://docs.b4ai.xyz)"
        : "this copy of the b4ai package has no download list (it was not installed from npm). Install the " +
            "program with Rust (cargo install --locked --git https://github.com/elwyndraker/b4ai b4ai-cli), " +
            "or set B4AI_BIN to its path.",
    );
  }

  const url = `${process.env.B4AI_DOWNLOAD_URL || `${RELEASES}/v${VERSION}`}/${asset}`;
  log(`Downloading the b4ai program ${VERSION} for ${system} (once)...`);
  const response = await fetch(url);
  if (!response.ok) throw new Error(`could not download ${url}: HTTP ${response.status}`);
  const packed = Buffer.from(await response.arrayBuffer());

  const actual = createHash("sha256").update(packed).digest("hex");
  if (actual !== expected) {
    throw new Error(`the download from ${url} does not match its published checksum, so it was not used`);
  }

  const dir = cacheDir();
  mkdirSync(dir, { recursive: true });
  const final = join(dir, exe);
  const partial = `${final}.${process.pid}.part`;
  try {
    writeFileSync(partial, gunzipSync(packed), { mode: 0o755 });
    chmodSync(partial, 0o755);
    renameSync(partial, final); // atomic, so a half-written program is never used
  } finally {
    rmSync(partial, { force: true });
  }
  log(`Saved to ${final}`);
  return final;
}
