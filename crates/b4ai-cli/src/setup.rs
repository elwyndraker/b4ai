//! `b4ai setup`: get a browser, check that it works, and connect `b4ai` to the
//! AI apps installed on this machine (Claude Code, Claude Desktop, Cursor,
//! VS Code, Windsurf, Gemini CLI, Codex).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail, ensure};
use b4ai_chromium::{ChromiumBackend, Config};
use b4ai_core::{Action, Mode, Session};
use serde_json::{Value, json};

use crate::BrowserArgs;

/// The name `b4ai` is registered under in each app.
const SERVER: &str = "b4ai";
/// Google's list of Chrome for Testing builds.
const CFT_URL: &str =
    "https://googlechromelabs.github.io/chrome-for-testing/last-known-good-versions-with-downloads.json";
/// Downloads are only accepted from Google's Chrome for Testing storage.
const CFT_STORAGE: &str = "https://storage.googleapis.com/chrome-for-testing-public/";

pub struct Options {
    /// Only these apps; empty means every app found.
    pub apps: Vec<String>,
    pub dry_run: bool,
    pub no_popup: bool,
    pub skip_browser: bool,
}

pub async fn doctor(args: &BrowserArgs) -> Result<()> {
    say!("b4AI {}", env!("CARGO_PKG_VERSION"));
    let mut failures = 0;
    match args.policy() {
        Ok(_) => say!("Policy loaded"),
        Err(_) => {
            failures += 1;
            say!("Policy unavailable or invalid. Check its syntax and read permissions.");
        }
    }
    match b4ai_blocklist::cached_lists() {
        Ok(n) => say!(
            "Fresh readable filter lists {n}/{} (missing or stale lists refresh on use)",
            b4ai_blocklist::LISTS.len()
        ),
        Err(_) => say!("Filter cache unavailable. Check B4AI_CACHE_DIR."),
    }
    let home = home().context("cannot find your home folder")?;
    let exe = std::env::current_exe()?.canonicalize()?;
    let mut server_args = vec!["mcp".to_string()];
    if let Some(cmd) = popup_command() {
        server_args.extend(["--approve-cmd".to_string(), cmd]);
    }
    for app in App::ALL.iter().copied() {
        let state = match app.install(&home, &exe, &server_args, true) {
            Ok(Outcome::NotInstalled) => continue,
            Ok(Outcome::Added) => "no b4AI entry",
            Ok(Outcome::Unchanged) => "configured",
            Ok(Outcome::Updated | Outcome::LeftAlone(_)) => "custom or different b4AI configuration",
            Err(_) => {
                failures += 1;
                "cannot read configuration, check format and permissions"
            }
        };
        say!("{} MCP: {state}", app.name());
    }
    let chrome = args.chrome.clone().or_else(b4ai_cdp::find_chrome).context("no browser found, run b4ai setup")?;
    say!("Browser {}", chrome.display());
    check_browser(Some(chrome)).await?;
    say!("Browser opened and read a local page");
    ensure!(failures == 0, "{failures} configuration checks failed");
    Ok(())
}

pub async fn run(args: &BrowserArgs, opts: Options) -> Result<()> {
    let wanted: Vec<App> = match opts.apps.is_empty() {
        true => App::ALL.to_vec(),
        false => opts.apps.iter().map(|a| App::parse(a)).collect::<Result<_>>()?,
    };
    if opts.dry_run {
        say!("Dry run: nothing is downloaded or changed.\n");
    }

    say!("1. Browser");
    let chrome = args.chrome.clone().or_else(b4ai_cdp::find_chrome);
    match &chrome {
        Some(path) => say!("   found {}", path.display()),
        None if opts.skip_browser => bail!("no browser found, and --skip-browser was given"),
        None if opts.dry_run => say!("   none found; would download Google's headless Chrome"),
        None => {
            let path = install_browser().await?;
            say!("   installed {}", path.display());
        }
    }
    if !opts.dry_run {
        check_browser(args.chrome.clone().or_else(b4ai_cdp::find_chrome)).await?;
        say!("   ✓ it opens pages");
    }

    say!("\n2. Approvals");
    let popup = if opts.no_popup { None } else { popup_command() };
    match &popup {
        Some(_) => say!(
            "   Payments, messages, deletions and logins are shown to you first: in the app if it can ask,\n   \
             otherwise in a desktop pop-up."
        ),
        None => say!(
            "   Payments, messages, deletions and logins are shown to you first in apps that can ask.\n   \
             Where nobody can be asked, they are refused.{}",
            if opts.no_popup { "" } else { " (No pop-up tool found: install zenity for desktop pop-ups.)" }
        ),
    }

    say!("\n3. AI apps");
    let exe = std::env::current_exe().and_then(|p| p.canonicalize()).context("finding the b4AI program")?;
    let mut server_args = vec!["mcp".to_string()];
    if let Some(cmd) = &popup {
        server_args.push("--approve-cmd".into());
        server_args.push(cmd.clone());
    }
    let home = home().context("cannot find your home folder")?;
    let mut added = 0;
    for app in wanted {
        let line = match app.install(&home, &exe, &server_args, opts.dry_run) {
            Ok(Outcome::NotInstalled) if opts.apps.is_empty() => continue,
            Ok(Outcome::NotInstalled) => format!("– {}: not installed", app.name()),
            Ok(o) => {
                added += 1;
                format!("✓ {}: {}", app.name(), o.describe(opts.dry_run))
            }
            Err(e) => format!("✗ {}: {e:#}", app.name()),
        };
        say!("   {line}");
    }
    if added == 0 {
        say!("   No supported AI apps found. To add b4AI by hand, run it as an MCP server:");
        say!("   {}", shell_line(&exe, &server_args));
    }

    say!("\nDone. Restart your AI app, then ask it something like:");
    say!("   \"Open news.ycombinator.com and tell me the top three stories.\"");
    if exe.components().any(|c| c.as_os_str() == "target") {
        say!(
            "\nNote: the apps point at {}. If you move or rebuild b4AI elsewhere, run b4ai setup again.",
            exe.display()
        );
    }
    Ok(())
}

/// Download Google's headless Chrome ("Chrome for Testing", stable channel)
/// into b4AI's own cache folder. Returns the browser's path.
pub async fn install_browser() -> Result<PathBuf> {
    let platform = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "linux64",
        ("macos", "aarch64") => "mac-arm64",
        ("macos", "x86_64") => "mac-x64",
        ("windows", "x86_64") => "win64",
        ("windows", "x86") => "win32",
        (os, arch) => bail!(
            "Google has no ready-made headless Chrome for {os}/{arch}. Install Chromium with your package manager \
             (for example `sudo apt install chromium`) and run b4ai setup again."
        ),
    };
    let http = reqwest::Client::new();
    let info: Value =
        http.get(CFT_URL).send().await?.error_for_status()?.json().await.context("reading Google's list")?;
    let stable = &info["channels"]["Stable"];
    let version = stable["version"].as_str().context("no stable version in Google's list")?;
    ensure!(version.split('.').all(|p| p.parse::<u32>().is_ok()), "unexpected version '{version}'");
    let url = stable["downloads"]["chrome-headless-shell"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|d| d["platform"] == platform)
        .and_then(|d| d["url"].as_str())
        .with_context(|| format!("no headless Chrome for {platform} in Google's list"))?;
    ensure!(url.starts_with(CFT_STORAGE), "unexpected download location {url}");

    let dir = b4ai_cdp::browsers_dir().context("cannot find a cache folder (set B4AI_CACHE_DIR)")?;
    let dest = dir.join(format!("chrome-headless-shell-{version}"));
    if let Some(bin) = find_shell(&dest) {
        return Ok(bin);
    }
    say!("   downloading headless Chrome {version} for {platform}");
    let zip = download(&http, url).await?;
    say!("   unpacking");
    std::fs::create_dir_all(&dir)?;
    // Unpack next to the destination, then move it into place in one step, so
    // an interrupted install never looks finished.
    let tmp = tempfile::tempdir_in(&dir)?;
    let unpack_to = tmp.path().to_path_buf();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip)).context("reading the download")?;
        archive.extract(&unpack_to).context("unpacking the download")
    })
    .await??;
    find_shell(tmp.path()).context("the download has no headless Chrome in it")?;
    std::fs::rename(tmp.keep(), &dest).context("moving the browser into place")?;
    find_shell(&dest).context("browser missing after install")
}

/// Download into memory, showing progress: a live percentage on a terminal,
/// a line every quarter otherwise.
async fn download(http: &reqwest::Client, url: &str) -> Result<Vec<u8>> {
    use std::io::{IsTerminal, Write};
    let mut resp = http.get(url).send().await?.error_for_status()?;
    let total = resp.content_length().unwrap_or(0);
    let live = std::io::stdout().is_terminal();
    let mut data = Vec::with_capacity(total as usize);
    let mut shown = 0;
    while let Some(chunk) = resp.chunk().await.context("downloading")? {
        data.extend_from_slice(&chunk);
        if total == 0 {
            continue;
        }
        let pct = data.len() as u64 * 100 / total;
        let step = if live { 1 } else { 25 };
        // 100% is only reached on the last byte, and `shown` is then at most
        // 100 - step, so this prints it exactly once (an empty final chunk
        // used to print it twice).
        if pct >= shown + step {
            shown = pct - pct % step;
            let line = format!("   {pct:>3}%  {} of {} MB", data.len() / 1_000_000, total / 1_000_000);
            let mut out = std::io::stdout();
            let _ = if live { write!(out, "\r{line}") } else { writeln!(out, "{line}") };
            let _ = out.flush();
        }
    }
    if live && total > 0 {
        say!();
    }
    Ok(data)
}

/// `<dir>/<platform folder>/chrome-headless-shell`.
fn find_shell(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path().join(b4ai_cdp::HEADLESS_SHELL)).find(|p| p.is_file())
}

/// Start the browser, open a page and read it back.
async fn check_browser(chrome: Option<PathBuf>) -> Result<()> {
    let opts = b4ai_cdp::LaunchOptions { executable: chrome, ..Default::default() };
    let cfg =
        Config { block_ads: false, reject_cookies: false, domains: None, wallet: None, dev: false, identity: None };
    let backend = match ChromiumBackend::launch(opts, cfg).await {
        Ok(b) => b,
        Err(e) => {
            let hint = if cfg!(target_os = "linux") {
                "\nOn Linux this usually means system libraries are missing. On Debian/Ubuntu:\n  \
                 sudo apt-get install -y libnss3 libatk-bridge2.0-0 libgbm1 libxkbcommon0 libasound2t64\n\
                 (or `npx playwright install-deps chromium`), then run b4ai setup again."
            } else {
                ""
            };
            return Err(anyhow!("the browser would not start: {e:#}{hint}"));
        }
    };
    let mut s = Session::new(backend);
    let result = async {
        s.act(Action::Navigate { url: "data:text/html,<h1>b4AI works</h1>".into() }).await?;
        let page = s.observe(Mode::Read).await?;
        ensure!(page.contains("b4AI works"), "the browser started but could not show a page:\n{page}");
        Ok(())
    }
    .await;
    s.backend.close().await;
    result
}

/// A command that asks the person with a desktop pop-up, if this system has
/// one. `b4ai` runs it with `sh -c`; exit code 0 means yes. The question is in
/// $B4AI_APPROVAL.
fn popup_command() -> Option<String> {
    if cfg!(target_os = "macos") {
        return Some(
            r#"osascript -e 'display dialog (system attribute "B4AI_APPROVAL") with title "b4ai: allow this?" buttons {"Deny", "Allow"} default button "Deny" cancel button "Deny" with icon caution'"#
                .into(),
        );
    }
    if cfg!(target_os = "linux") {
        if on_path("zenity").is_some() {
            return Some(
                r#"zenity --question --no-markup --title="b4ai: allow this?" --width=440 --text="$B4AI_APPROVAL""#
                    .into(),
            );
        }
        if on_path("kdialog").is_some() {
            return Some(r#"kdialog --title "b4ai: allow this?" --yesno "$B4AI_APPROVAL""#.into());
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum App {
    ClaudeCode,
    ClaudeDesktop,
    Cursor,
    VsCode,
    Windsurf,
    Gemini,
    Codex,
}

#[derive(Debug, PartialEq)]
enum Outcome {
    NotInstalled,
    Added,
    Updated,
    Unchanged,
    /// An `b4ai` entry exists that we leave alone (file formats we don't rewrite).
    LeftAlone(String),
}

impl Outcome {
    fn describe(&self, dry_run: bool) -> String {
        match (self, dry_run) {
            (Outcome::Added, false) => "added".into(),
            (Outcome::Added, true) => "would add".into(),
            (Outcome::Updated, false) => "updated (backup saved as .bak)".into(),
            (Outcome::Updated, true) => "would update".into(),
            (Outcome::Unchanged, _) => "already set up".into(),
            (Outcome::LeftAlone(why), _) => why.clone(),
            (Outcome::NotInstalled, _) => "not installed".into(),
        }
    }
}

impl App {
    const ALL: [App; 7] =
        [App::ClaudeCode, App::ClaudeDesktop, App::Cursor, App::VsCode, App::Windsurf, App::Gemini, App::Codex];

    fn parse(s: &str) -> Result<App> {
        let s = s.to_ascii_lowercase().replace(['_', ' '], "-");
        App::ALL.into_iter().find(|a| a.id() == s).ok_or_else(|| {
            let ids: Vec<_> = App::ALL.iter().map(|a| a.id()).collect();
            anyhow!("unknown app '{s}'; choose from {}", ids.join(", "))
        })
    }

    fn id(self) -> &'static str {
        match self {
            App::ClaudeCode => "claude-code",
            App::ClaudeDesktop => "claude-desktop",
            App::Cursor => "cursor",
            App::VsCode => "vscode",
            App::Windsurf => "windsurf",
            App::Gemini => "gemini",
            App::Codex => "codex",
        }
    }

    fn name(self) -> &'static str {
        match self {
            App::ClaudeCode => "Claude Code",
            App::ClaudeDesktop => "Claude Desktop",
            App::Cursor => "Cursor",
            App::VsCode => "VS Code",
            App::Windsurf => "Windsurf",
            App::Gemini => "Gemini CLI",
            App::Codex => "Codex",
        }
    }

    fn install(self, home: &Path, exe: &Path, args: &[String], dry_run: bool) -> Result<Outcome> {
        let entry = json!({ "command": exe, "args": args });
        let config = app_config_dir(home);
        let json_app = |installed: PathBuf, file: PathBuf, key: &str, entry: Value| {
            if !installed.is_dir() {
                return Ok(Outcome::NotInstalled);
            }
            update_json(&file, key, entry, dry_run)
        };
        match self {
            App::ClaudeCode => {
                let Some(claude) = on_path("claude") else { return Ok(Outcome::NotInstalled) };
                claude_code(&claude, exe, args, dry_run)
            }
            App::ClaudeDesktop => {
                let dir = config.join("Claude");
                json_app(dir.clone(), dir.join("claude_desktop_config.json"), "mcpServers", entry)
            }
            App::Cursor => json_app(home.join(".cursor"), home.join(".cursor/mcp.json"), "mcpServers", entry),
            App::VsCode => {
                let dir = config.join("Code").join("User");
                let entry = json!({ "type": "stdio", "command": exe, "args": args });
                json_app(dir.clone(), dir.join("mcp.json"), "servers", entry)
            }
            App::Windsurf => {
                let dir = home.join(".codeium").join("windsurf");
                json_app(dir.clone(), dir.join("mcp_config.json"), "mcpServers", entry)
            }
            App::Gemini => json_app(home.join(".gemini"), home.join(".gemini/settings.json"), "mcpServers", entry),
            App::Codex => {
                let dir = home.join(".codex");
                if !dir.is_dir() {
                    return Ok(Outcome::NotInstalled);
                }
                update_codex(&dir.join("config.toml"), exe, args, dry_run)
            }
        }
    }
}

/// Register with Claude Code through its own CLI, for the user (all projects).
fn claude_code(claude: &Path, exe: &Path, args: &[String], dry_run: bool) -> Result<Outcome> {
    let existing = std::process::Command::new(claude).args(["mcp", "get", SERVER]).output();
    let exists = existing.as_ref().is_ok_and(|o| o.status.success());
    if let Ok(o) = &existing {
        let shown = String::from_utf8_lossy(&o.stdout);
        if exists && shown.contains(&*exe.to_string_lossy()) && args.iter().all(|a| shown.contains(a.as_str())) {
            return Ok(Outcome::Unchanged);
        }
    }
    if dry_run {
        return Ok(if exists { Outcome::Updated } else { Outcome::Added });
    }
    if exists {
        // Remove from whichever scope it was added in, so the new one applies.
        for scope in ["user", "local", "project"] {
            let _ = std::process::Command::new(claude).args(["mcp", "remove", "--scope", scope, SERVER]).output();
        }
    }
    let out = std::process::Command::new(claude)
        .args(["mcp", "add", "--scope", "user", SERVER, "--"])
        .arg(exe)
        .args(args)
        .output()
        .context("running `claude mcp add`")?;
    if !out.status.success() {
        bail!("`claude mcp add` failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(if exists { Outcome::Updated } else { Outcome::Added })
}

/// Set `root[key][SERVER] = entry` in a JSON config file, keeping everything
/// else. A changed file is backed up to `<file>.bak` first.
fn update_json(path: &Path, key: &str, entry: Value, dry_run: bool) -> Result<Outcome> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let mut root: Value = match text.as_deref().map(str::trim) {
        None | Some("") => json!({}),
        Some(t) => serde_json::from_str(t).map_err(|_| {
            anyhow!(
                "could not read {} (it may contain comments); add this under \"{key}\" by hand:\n     \"{SERVER}\": {entry}",
                path.display()
            )
        })?,
    };
    let servers = root
        .as_object_mut()
        .with_context(|| format!("{} is not a JSON object", path.display()))?
        .entry(key)
        .or_insert_with(|| json!({}));
    let servers =
        servers.as_object_mut().with_context(|| format!("\"{key}\" in {} is not an object", path.display()))?;
    let outcome = match servers.get(SERVER) {
        Some(old) if *old == entry => return Ok(Outcome::Unchanged),
        Some(_) => Outcome::Updated,
        None => Outcome::Added,
    };
    servers.insert(SERVER.into(), entry);
    if dry_run {
        return Ok(outcome);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if let Some(old) = &text {
        std::fs::write(backup_path(path), old).context("saving a backup")?;
    }
    write_atomic(path, &(serde_json::to_string_pretty(&root)? + "\n"))?;
    Ok(outcome)
}

/// Add `[mcp_servers.b4ai]` to Codex's config.toml. An existing entry is left
/// alone, so we never rewrite a TOML file we don't fully understand.
fn update_codex(path: &Path, exe: &Path, args: &[String], dry_run: bool) -> Result<Outcome> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).context("reading Codex configuration"),
    };
    let header = format!("[mcp_servers.{SERVER}]");
    if text.lines().any(|l| l.trim() == header) {
        return Ok(if text.contains(&*exe.to_string_lossy()) {
            Outcome::Unchanged
        } else {
            Outcome::LeftAlone(format!("already has {header}; left alone (edit {} to change it)", path.display()))
        });
    }
    if dry_run {
        return Ok(Outcome::Added);
    }
    // JSON strings are valid TOML basic strings.
    let block = format!(
        "{}{header}\ncommand = {}\nargs = {}\n",
        if text.is_empty() || text.ends_with("\n\n") {
            ""
        } else if text.ends_with('\n') {
            "\n"
        } else {
            "\n\n"
        },
        serde_json::to_string(&exe.to_string_lossy())?,
        serde_json::to_string(args)?,
    );
    if !text.is_empty() {
        std::fs::write(backup_path(path), &text).context("saving a backup")?;
    }
    write_atomic(path, &(text + &block))?;
    Ok(Outcome::Added)
}

fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".bak");
    path.with_file_name(name)
}

fn write_atomic(path: &Path, contents: &str) -> Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    std::io::Write::write_all(&mut tmp, contents.as_bytes())?;
    tmp.persist(path).with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from)
}

/// Where desktop apps keep their settings.
fn app_config_dir(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| home.join("AppData/Roaming"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"))
    }
}

fn on_path(name: &str) -> Option<PathBuf> {
    let exts: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ".bat"] } else { &[""] };
    std::env::split_paths(&std::env::var_os("PATH")?)
        .flat_map(|dir| exts.iter().map(move |ext| dir.join(format!("{name}{ext}"))))
        .find(|p| p.is_file())
}

/// The server command as one line a person can paste into a shell.
fn shell_line(exe: &Path, args: &[String]) -> String {
    let quote = |s: &str| {
        if s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./=:".contains(c)) {
            s.to_string()
        } else {
            format!("'{}'", s.replace('\'', r"'\''"))
        }
    };
    std::iter::once(quote(&exe.to_string_lossy())).chain(args.iter().map(|a| quote(a))).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args() -> Vec<String> {
        vec!["mcp".into(), "--approve-cmd".into(), r#"zenity --text="$B4AI_APPROVAL""#.into()]
    }

    #[test]
    fn json_config_keeps_other_settings_and_backs_up() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mcp.json");
        std::fs::write(&file, r#"{"theme":"dark","mcpServers":{"other":{"command":"x"}}}"#).unwrap();
        let entry = json!({ "command": "/bin/b4ai", "args": args() });

        assert_eq!(update_json(&file, "mcpServers", entry.clone(), true).unwrap(), Outcome::Added);
        assert!(!std::fs::read_to_string(&file).unwrap().contains("/bin/b4ai"), "dry run must not write");

        assert_eq!(update_json(&file, "mcpServers", entry.clone(), false).unwrap(), Outcome::Added);
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(v["theme"], "dark");
        assert_eq!(v["mcpServers"]["other"]["command"], "x");
        assert_eq!(v["mcpServers"]["b4ai"], entry);
        assert!(dir.path().join("mcp.json.bak").is_file());

        assert_eq!(update_json(&file, "mcpServers", entry, false).unwrap(), Outcome::Unchanged);
        let moved = json!({ "command": "/opt/b4ai", "args": ["mcp"] });
        assert_eq!(update_json(&file, "mcpServers", moved, false).unwrap(), Outcome::Updated);
    }

    #[test]
    fn json_config_created_when_missing_and_refused_when_unreadable() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sub/settings.json");
        update_json(&file, "servers", json!({ "command": "/bin/b4ai" }), false).unwrap();
        assert!(std::fs::read_to_string(&file).unwrap().contains("/bin/b4ai"));

        let commented = dir.path().join("vscode.json");
        std::fs::write(&commented, "// my servers\n{\"servers\":{}}").unwrap();
        let err = update_json(&commented, "servers", json!({}), false).unwrap_err().to_string();
        assert!(err.contains("by hand"), "{err}");
        assert_eq!(std::fs::read_to_string(&commented).unwrap(), "// my servers\n{\"servers\":{}}");
    }

    #[test]
    fn codex_block_is_valid_toml_and_never_duplicated() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        std::fs::write(&file, "model = \"o4\"").unwrap();
        let exe = Path::new("/home/me/my tools/b4ai");
        assert_eq!(update_codex(&file, exe, &args(), false).unwrap(), Outcome::Added);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.starts_with("model = \"o4\"\n\n[mcp_servers.b4ai]\n"), "{text}");
        assert!(text.contains(r#"args = ["mcp","--approve-cmd","zenity --text=\"$B4AI_APPROVAL\""]"#), "{text}");
        assert_eq!(update_codex(&file, exe, &args(), false).unwrap(), Outcome::Unchanged);
        assert!(matches!(
            update_codex(&file, Path::new("/other/b4ai"), &args(), false).unwrap(),
            Outcome::LeftAlone(_)
        ));
        assert_eq!(std::fs::read_to_string(&file).unwrap().matches("[mcp_servers.b4ai]").count(), 1);
    }

    #[test]
    fn apps_by_name() {
        assert_eq!(App::parse("Claude Code").unwrap(), App::ClaudeCode);
        assert_eq!(App::parse("vscode").unwrap(), App::VsCode);
        assert!(App::parse("netscape").unwrap_err().to_string().contains("claude-desktop"));
    }

    #[test]
    fn shell_line_quotes_what_needs_it() {
        let line = shell_line(Path::new("/usr/bin/b4ai"), &args());
        assert_eq!(line, r#"/usr/bin/b4ai mcp --approve-cmd 'zenity --text="$B4AI_APPROVAL"'"#);
    }
}
