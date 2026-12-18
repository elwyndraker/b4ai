//! Token benchmark: how many tokens does an agent pay to see one page?
//! With `--obscura`, also how long each browser takes to open it and how much
//! memory it uses.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use b4ai_core::{Action, Mode};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout};

use crate::BrowserArgs;

/// Claude bills an image at roughly width × height / 750 tokens.
const SCREENSHOT_TOKENS: usize = 1280 * 900 / 750;
/// Pinned so results are reproducible.
const PLAYWRIGHT_MCP: &str = "@playwright/mcp@0.0.86";
/// Obscura's default `browser_snapshot` budget, in characters.
const OBSCURA_DEFAULT_CHARS: u64 = 4000;

pub async fn run(
    args: &BrowserArgs,
    mut urls: Vec<String>,
    file: Option<PathBuf>,
    playwright: bool,
    obscura: Option<PathBuf>,
) -> Result<()> {
    if let Some(f) = file {
        let list = std::fs::read_to_string(&f).with_context(|| format!("reading {}", f.display()))?;
        urls.extend(list.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from));
    }
    anyhow::ensure!(!urls.is_empty(), "give at least one URL");
    let bpe = tiktoken_rs::o200k_base()?;
    let count = |s: &str| bpe.encode_ordinary(s).len();

    // Big snapshot limit so we measure whole pages, not the cut-off.
    let mut big = args.clone();
    big.max_chars = 2_000_000;
    big.no_wallet = true;
    let mut s = big.start(crate::no_human()).await?.session;
    let mut pw = if playwright { Some(McpServer::playwright(args).await?) } else { None };
    let mut ob = match &obscura {
        Some(path) => Some(McpServer::obscura(path).await?),
        None => None,
    };
    let other = if pw.is_some() { "Playwright MCP" } else { "a11y tree" };
    let mut memory = Memory::default();
    let mut speed_rows = Vec::new();
    let mut speed_totals = SpeedTotals::default();

    println!("Tokens to show one page to an agent (o200k tokenizer; screenshot ≈ {SCREENSHOT_TOKENS} at 1280×900)\n");
    println!(
        "| page | raw HTML | page text | {other} | b4AI full | b4AI act | full vs HTML | full vs {other} | act vs {other} |"
    );
    println!("|---|---:|---:|---:|---:|---:|---:|---:|---:|");
    let mut totals = [0usize; 5];
    for url in &urls {
        let row = async {
            let started = Instant::now();
            s.act(Action::Navigate { url: url.clone() }).await?;
            let ab_secs = started.elapsed().as_secs_f64();
            let html = s.backend.eval("document.documentElement.outerHTML").await?;
            let text = s.backend.eval("document.body ? document.body.innerText : ''").await?;
            let started = Instant::now();
            let other = match pw.as_mut() {
                Some(pw) => pw.playwright_navigate(url).await?,
                None => ax_tree(&s.backend).await.unwrap_or_default(),
            };
            let pw_secs = pw.as_ref().map(|_| started.elapsed().as_secs_f64());
            let full = s.observe(Mode::Full).await?;
            let act = s.observe(Mode::Act).await?;
            Ok::<_, anyhow::Error>((
                [
                    count(html.as_str().unwrap_or_default()),
                    count(text.as_str().unwrap_or_default()),
                    count(&other),
                    count(&full),
                    count(&act),
                ],
                ab_secs,
                pw_secs,
            ))
        }
        .await;
        let ab_row = match row {
            Ok((n, ab_secs, pw_secs)) => {
                for (t, v) in totals.iter_mut().zip(n) {
                    *t += v;
                }
                println!(
                    "| {} | {} | {} | {} | {} | {} | {} | {} | {} |",
                    short(url),
                    n[0],
                    n[1],
                    n[2],
                    n[3],
                    n[4],
                    ratio(n[0], n[3]),
                    ratio(n[2], n[3]),
                    ratio(n[2], n[4])
                );
                Some((n, ab_secs, pw_secs))
            }
            Err(e) => {
                println!("| {} | error: {} | | | | | | | |", short(url), cell(&e));
                None
            }
        };

        if let Some(ob) = ob.as_mut() {
            let view = ob.obscura_view(url).await;
            speed_rows.push(speed_row(url, ab_row, view, &count, &mut speed_totals));
        }
        memory.sample(pw.as_ref().and_then(McpServer::pid), ob.as_ref().and_then(McpServer::pid));
    }
    let t = totals;
    println!(
        "| **total** | **{}** | **{}** | **{}** | **{}** | **{}** | **{}** | **{}** | **{}** |",
        t[0],
        t[1],
        t[2],
        t[3],
        t[4],
        ratio(t[0], t[3]),
        ratio(t[2], t[3]),
        ratio(t[2], t[4])
    );
    if playwright {
        println!(
            "\nPlaywright MCP = {PLAYWRIGHT_MCP}: the browser_navigate response plus the snapshot file it points \
             the agent to. It runs its own browser, so pages can differ slightly between the two."
        );
    } else {
        println!(
            "\na11y tree = Chromium's accessibility tree printed in the style of Playwright MCP snapshots \
             (an approximation; use --playwright for the real thing)."
        );
    }
    println!("page text = visible text only (no way to click anything).");

    if let Some(path) = &obscura {
        print_speed_table(path, &speed_rows, &speed_totals, playwright);
    }
    memory.print(playwright, obscura.is_some());

    if let Some(pw) = pw {
        pw.stop().await;
    }
    if let Some(ob) = ob {
        ob.stop().await;
    }
    s.backend.close().await;
    Ok(())
}

/// What Obscura returned for one page.
struct ObscuraView {
    secs: f64,
    /// Navigate response plus a default (4,000-character) snapshot.
    default: String,
    /// Navigate response plus a whole-page snapshot.
    whole: String,
}

#[derive(Default)]
struct SpeedTotals {
    ab_secs: f64,
    ob_secs: f64,
    pw_secs: f64,
    ab_act: usize,
    ab_full: usize,
    ob_default: usize,
    ob_whole: usize,
    /// Pages where both b4AI and Obscura succeeded (only these are totalled).
    pages: usize,
}

fn speed_row(
    url: &str,
    b4ai: Option<([usize; 5], f64, Option<f64>)>,
    ob: Result<ObscuraView>,
    count: &impl Fn(&str) -> usize,
    t: &mut SpeedTotals,
) -> String {
    let ob = match ob {
        Ok(v) => v,
        Err(e) => return format!("| {} | | Obscura error: {} | | | | | | |", short(url), cell(&e)),
    };
    let (od, ow) = (count(&ob.default), count(&ob.whole));
    let Some((n, ab_secs, pw_secs)) = b4ai else {
        return format!("| {} | b4AI error | {:.2} | | | | {od} | {ow} | |", short(url), ob.secs);
    };
    t.pages += 1;
    t.ab_secs += ab_secs;
    t.ob_secs += ob.secs;
    t.pw_secs += pw_secs.unwrap_or_default();
    t.ab_act += n[4];
    t.ab_full += n[3];
    t.ob_default += od;
    t.ob_whole += ow;
    format!(
        "| {} | {:.2} | {:.2} | {} | {} | {} | {} | {} | {} |",
        short(url),
        ab_secs,
        ob.secs,
        pw_secs.map(|s| format!("{s:.2}")).unwrap_or_default(),
        n[4],
        n[3],
        od,
        ow,
        ratio(ow, n[3])
    )
}

fn print_speed_table(path: &Path, rows: &[String], t: &SpeedTotals, playwright: bool) {
    println!("\n## b4AI vs Obscura: seconds to open each page, and tokens to show it\n");
    println!(
        "| page | b4AI s | Obscura s | Playwright s | b4AI act | b4AI full | Obscura snapshot (default {OBSCURA_DEFAULT_CHARS} chars) | Obscura snapshot (whole page) | Obscura whole vs b4AI full |"
    );
    println!("|---|---:|---:|---:|---:|---:|---:|---:|---:|");
    for r in rows {
        println!("{r}");
    }
    println!(
        "| **total ({} pages)** | **{:.2}** | **{:.2}** | **{}** | **{}** | **{}** | **{}** | **{}** | **{}** |",
        t.pages,
        t.ab_secs,
        t.ob_secs,
        if playwright { format!("{:.2}", t.pw_secs) } else { String::new() },
        t.ab_act,
        t.ab_full,
        t.ob_default,
        t.ob_whole,
        ratio(t.ob_whole, t.ab_full)
    );
    println!(
        "\nObscura = `{} mcp` driven over stdio: browser_navigate (default wait: load), then browser_snapshot \
         once with its default budget and once with a whole-page budget. Seconds are from asking to navigate \
         until the browser says the page is ready; b4AI's include its own ready detection (network, DOM changes \
         and timers), and Playwright's include writing its snapshot.",
        path.display()
    );
}

/// Peak memory of each browser, sampled after every page. Counted as PSS
/// (shared memory split between the processes sharing it), summed over the
/// browser's whole process tree.
#[derive(Default)]
struct Memory {
    b4ai_chromium: u64,
    playwright: u64,
    obscura: u64,
}

impl Memory {
    fn sample(&mut self, pw: Option<u32>, ob: Option<u32>) {
        #[cfg(target_os = "linux")]
        {
            let parents = proc_parents();
            let me = std::process::id();
            for (&pid, &ppid) in &parents {
                if ppid != me {
                    continue;
                }
                let kb = tree_pss_kb(pid, &parents);
                let slot = if Some(pid) == pw {
                    &mut self.playwright
                } else if Some(pid) == ob {
                    &mut self.obscura
                } else {
                    &mut self.b4ai_chromium
                };
                *slot = (*slot).max(kb);
            }
        }
        let _ = (pw, ob);
    }

    fn print(&self, playwright: bool, obscura: bool) {
        if !cfg!(target_os = "linux") {
            return;
        }
        println!("\nPeak memory, sampled after each page (PSS over the whole process tree):");
        println!("- b4AI (Chromium): {} MB", self.b4ai_chromium / 1024);
        if playwright {
            println!("- Playwright MCP (Node.js + Chromium): {} MB", self.playwright / 1024);
        }
        if obscura {
            println!("- Obscura: {} MB", self.obscura / 1024);
        }
    }
}

/// pid → parent pid for every process we can see.
#[cfg(target_os = "linux")]
fn proc_parents() -> HashMap<u32, u32> {
    let mut out = HashMap::new();
    for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else { continue };
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else { continue };
        // The command name is in parentheses and can contain spaces; ppid is
        // the second field after it.
        let Some(rest) = stat.rsplit_once(')').map(|(_, r)| r) else { continue };
        if let Some(ppid) = rest.split_whitespace().nth(1).and_then(|p| p.parse().ok()) {
            out.insert(pid, ppid);
        }
    }
    out
}

#[cfg(target_os = "linux")]
fn tree_pss_kb(root: u32, parents: &HashMap<u32, u32>) -> u64 {
    let pss = |pid: u32| -> u64 {
        std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup"))
            .ok()
            .and_then(|s| {
                s.lines().find(|l| l.starts_with("Pss:")).and_then(|l| l.split_whitespace().nth(1)?.parse().ok())
            })
            .unwrap_or(0)
    };
    let mut total = pss(root);
    let mut stack = vec![root];
    while let Some(p) = stack.pop() {
        for (&child, &parent) in parents {
            if parent == p {
                total += pss(child);
                stack.push(child);
            }
        }
    }
    total
}

fn ratio(base: usize, ours: usize) -> String {
    if ours == 0 { "-".into() } else { format!("{:.1}x", base as f64 / ours as f64) }
}

fn short(url: &str) -> String {
    url.trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_start_matches("www.")
        .chars()
        .take(40)
        .collect()
}

/// An error, safe to put in a Markdown table cell.
fn cell(e: &anyhow::Error) -> String {
    format!("{e:#}").replace('|', "/").replace('\n', " ")
}

/// Another browser's MCP server, driven over stdio like an agent would.
struct McpServer {
    name: &'static str,
    child: Child,
    stdin: ChildStdin,
    stdout: Lines<BufReader<ChildStdout>>,
    dir: tempfile::TempDir,
    next_id: u64,
}

impl McpServer {
    async fn start(name: &'static str, program: &Path, args: Vec<OsString>, dir: tempfile::TempDir) -> Result<Self> {
        let mut child = tokio::process::Command::new(program)
            .args(args)
            .current_dir(dir.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("starting {name} ({})", program.display()))?;
        let stdin = child.stdin.take().expect("piped");
        let stdout = BufReader::new(child.stdout.take().expect("piped")).lines();
        let mut server = Self { name, child, stdin, stdout, dir, next_id: 1 };
        server
            .request(
                "initialize",
                json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "b4ai-bench", "version": "0" } }),
            )
            .await?;
        server.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).await?;
        Ok(server)
    }

    async fn playwright(args: &BrowserArgs) -> Result<Self> {
        let chrome =
            args.chrome.clone().or_else(b4ai_cdp::find_chrome).context("no Chromium found for Playwright MCP")?;
        let dir = tempfile::tempdir()?;
        let mut a: Vec<OsString> =
            ["-y", PLAYWRIGHT_MCP, "--headless", "--isolated", "--executable-path"].map(OsString::from).into();
        a.push(chrome.into());
        a.push("--output-dir".into());
        a.push(dir.path().into());
        Self::start("Playwright MCP", Path::new("npx"), a, dir)
            .await
            .context("is Node.js installed? Playwright MCP runs through npx")
    }

    async fn obscura(path: &Path) -> Result<Self> {
        Self::start("Obscura", path, vec!["mcp".into()], tempfile::tempdir()?).await
    }

    fn pid(&self) -> Option<u32> {
        self.child.id()
    }

    async fn send(&mut self, msg: Value) -> Result<()> {
        self.stdin.write_all(format!("{msg}\n").as_bytes()).await?;
        self.stdin.flush().await?;
        Ok(())
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let name = self.name;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })).await?;
        let wait = async {
            while let Some(line) = self.stdout.next_line().await? {
                let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
                if msg["id"] == id {
                    if let Some(e) = msg.get("error") {
                        bail!("{name} error: {e}");
                    }
                    return Ok(msg["result"].clone());
                }
            }
            bail!("{name} exited")
        };
        tokio::time::timeout(Duration::from_secs(120), wait).await.with_context(|| format!("{name} timed out"))?
    }

    /// Everything the agent has to read after navigating with Playwright MCP:
    /// the response text and the snapshot file it links to. If Playwright's
    /// snapshot comes back empty (taken before the page was ready), an agent
    /// has to ask again, so we do too and count both.
    async fn playwright_navigate(&mut self, url: &str) -> Result<String> {
        let (mut out, mut snapshot) = self.call_tool("browser_navigate", json!({ "url": url })).await?;
        if snapshot.trim().is_empty() {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let (again, snap) = self.call_tool("browser_snapshot", json!({})).await?;
            out.push_str(&again);
            snapshot = snap;
        }
        out.push_str(&snapshot);
        Ok(out)
    }

    /// Obscura's navigate reply carries no page content, so an agent has to
    /// ask for a snapshot. We time the navigation, then take the snapshot
    /// both with Obscura's default budget and with room for the whole page.
    async fn obscura_view(&mut self, url: &str) -> Result<ObscuraView> {
        let started = Instant::now();
        let (nav, _) = self.call_tool("browser_navigate", json!({ "url": url })).await?;
        let secs = started.elapsed().as_secs_f64();
        let (default, _) = self.call_tool("browser_snapshot", json!({ "max_chars": OBSCURA_DEFAULT_CHARS })).await?;
        let (whole, _) = self.call_tool("browser_snapshot", json!({ "max_chars": 2_000_000 })).await?;
        Ok(ObscuraView { secs, default: format!("{nav}{default}"), whole: format!("{nav}{whole}") })
    }

    /// Call a tool; returns (response text, contents of linked snapshot files).
    async fn call_tool(&mut self, name: &str, arguments: Value) -> Result<(String, String)> {
        let r = self.request("tools/call", json!({ "name": name, "arguments": arguments })).await?;
        let mut text = String::new();
        for c in r["content"].as_array().into_iter().flatten() {
            if let Some(t) = c["text"].as_str() {
                text.push_str(t);
                text.push('\n');
            }
        }
        if r["isError"].as_bool() == Some(true) {
            bail!("{} {name} failed: {}", self.name, text.trim());
        }
        let mut files = String::new();
        for file in linked_files(&text) {
            let path = if Path::new(&file).is_absolute() { PathBuf::from(&file) } else { self.dir.path().join(&file) };
            // The file can be written a moment after the response.
            for _ in 0..20 {
                if std::fs::metadata(&path).is_ok_and(|m| m.len() > 0) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            files.push_str(&std::fs::read_to_string(&path).unwrap_or_default());
        }
        Ok((text, files))
    }

    async fn stop(mut self) {
        let _ = self.child.kill().await;
        drop(self.dir);
    }
}

/// Paths of `.yml`/`.md` files linked as `[label](path)` in a response.
fn linked_files(text: &str) -> Vec<String> {
    text.split("](")
        .skip(1)
        .filter_map(|rest| rest.split(')').next())
        .filter(|p| p.ends_with(".yml") || p.ends_with(".yaml") || p.ends_with(".md"))
        .map(String::from)
        .collect()
}

/// Print Chromium's accessibility tree like a Playwright MCP snapshot:
/// `- role "name" [ref=eN]`, indented by depth.
async fn ax_tree(backend: &b4ai_chromium::ChromiumBackend) -> Result<String> {
    let r = backend.cdp("Accessibility.getFullAXTree", json!({})).await?;
    let nodes = r["nodes"].as_array().context("no AX nodes")?;
    let by_id: HashMap<&str, &Value> = nodes.iter().filter_map(|n| Some((n["nodeId"].as_str()?, n))).collect();
    let root = nodes.first().context("empty AX tree")?;
    let mut out = String::new();
    let mut refs = 0usize;
    print_ax(root, &by_id, 0, &mut out, &mut refs);
    Ok(out)
}

fn print_ax(node: &Value, by_id: &HashMap<&str, &Value>, depth: usize, out: &mut String, refs: &mut usize) {
    let role = node["role"]["value"].as_str().unwrap_or_default();
    let name = node["name"]["value"].as_str().unwrap_or_default().trim();
    let ignored = node["ignored"].as_bool().unwrap_or(false);
    let skip = ignored
        || matches!(role, "InlineTextBox" | "LineBreak" | "none" | "presentation")
        || (matches!(role, "generic" | "RootWebArea") && name.is_empty());
    let next_depth = if skip { depth } else { depth + 1 };
    if !skip {
        let indent = "  ".repeat(depth);
        if role == "StaticText" {
            out.push_str(&format!("{indent}- text: {name}\n"));
        } else {
            *refs += 1;
            if name.is_empty() {
                out.push_str(&format!("{indent}- {role} [ref=e{refs}]\n"));
            } else {
                out.push_str(&format!("{indent}- {role} \"{name}\" [ref=e{refs}]\n"));
            }
        }
    }
    if role == "StaticText" {
        return;
    }
    for child in node["childIds"].as_array().into_iter().flatten() {
        if let Some(c) = child.as_str().and_then(|id| by_id.get(id)) {
            print_ax(c, by_id, next_depth, out, refs);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_linked_snapshot_files() {
        let t = "### Snapshot\n- [Snapshot](.playwright-mcp/page-1.yml)\n- [Doc](https://x.y/z)";
        assert_eq!(linked_files(t), vec![".playwright-mcp/page-1.yml"]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn finds_own_parent() {
        let parents = proc_parents();
        assert!(parents.contains_key(&std::process::id()));
        assert!(tree_pss_kb(std::process::id(), &parents) > 0);
    }
}
