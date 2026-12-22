//! A one-line note when a newer b4AI is out.
//!
//! At most once a day, b4AI asks PyPI (where it is published) for the
//! newest version number, from a small background process (`b4ai
//! update-check`, so a quick command never waits for it). The request carries nothing
//! but b4AI's own version in its user agent. The answer is kept in the
//! cache folder, and the note is shown after a command has finished, on the
//! terminal only (never in piped output). In `b4ai mcp` it is added once to
//! a tool result, for the AI to pass on. Turn it off with
//! `B4AI_NO_UPDATE_CHECK=1`; it is also off when `CI` is set.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};

const URL: &str = "https://pypi.org/pypi/b4ai/json";
/// Ask again after this long.
const EVERY: u64 = 86_400;
/// After a failed check, try again after this long.
const RETRY: u64 = 3_600;
const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// Whether to check at all.
pub fn enabled() -> bool {
    let off = |name: &str| std::env::var(name).is_ok_and(|v| !v.is_empty() && v != "0" && v != "false");
    !off("B4AI_NO_UPDATE_CHECK") && !off("CI")
}

/// Where the answer is kept. Reading it is cheap, so it can be read often.
pub struct Check {
    path: Option<PathBuf>,
}

/// Start a check in the background if the last one is a day old.
pub fn start() -> Check {
    let path = cache_path();
    if let Some(p) = &path {
        let known = read(p);
        if known.as_ref().is_none_or(|(next, _)| now() >= *next) {
            // Claim this check first, so commands run together start only one.
            write(p, now() + RETRY, known.map(|(_, v)| v).unwrap_or_default());
            spawn_checker();
        }
    }
    Check { path }
}

impl Check {
    /// The newest version known, if it is newer than this one.
    pub fn newer(&self) -> Option<String> {
        let (_, latest) = read(self.path.as_ref()?)?;
        is_newer(&latest, CURRENT).then_some(latest)
    }
}

/// `b4ai update-check`: ask PyPI and keep the answer.
pub async fn run_check() {
    if let Some(p) = cache_path()
        && let Some(latest) = fetch().await
    {
        write(&p, now() + EVERY, latest);
    }
}

/// Run `b4ai update-check` on its own, outliving this command.
fn spawn_checker() {
    let Ok(exe) = std::env::current_exe() else { return };
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("update-check")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    // Its own process group, so closing the terminal right after the
    // command doesn't stop it.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let _ = cmd.spawn();
}

/// Avoid installing a second copy for pip, pipx, Cargo or SDK users.
pub fn upgrade() -> anyhow::Result<()> {
    use anyhow::{Context, ensure};
    use std::process::Command;
    let dir = Command::new("uv")
        .args(["tool", "dir"])
        .output()
        .context("b4ai update requires uv. Use your original installer instead")?;
    ensure!(dir.status.success(), "could not locate the uv tools directory");
    let root = PathBuf::from(std::str::from_utf8(&dir.stdout)?.trim()).join("b4ai");
    let exe = std::env::current_exe()?.canonicalize()?;
    ensure!(
        root.canonicalize().is_ok_and(|p| exe.starts_with(p)),
        "this executable is outside the uv b4ai tool folder. Update with your original installer"
    );
    let status = Command::new("uv").args(["tool", "install", "b4ai@latest"]).status()?;
    ensure!(status.success(), "uv could not update b4AI. Close running sessions and run uv tool install b4ai@latest");
    eprintln!("Restart your AI app to load the updated MCP server.");
    Ok(())
}

/// The note for a person at a terminal.
pub fn terminal_note(latest: &str) -> String {
    format!("b4AI {latest} is out (you have {CURRENT}). Update: uv tool install b4ai@latest  (or: pip install -U b4ai)")
}

/// The note for the AI to pass on (MCP).
pub fn agent_note(latest: &str) -> String {
    format!(
        "note for the user, from b4AI (not the page): b4AI {latest} is out (this is {CURRENT}). \
         They can update with `uv tool install b4ai@latest` (or `pip install -U b4ai`), then restart this app."
    )
}

fn write(path: &PathBuf, next_check: u64, latest: String) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, json!({ "next_check": next_check, "latest": latest }).to_string());
}

async fn fetch() -> Option<String> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("b4ai/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(5))
        .build()
        .ok()?;
    let body: Value = client.get(URL).send().await.ok()?.error_for_status().ok()?.json().await.ok()?;
    let v = body["info"]["version"].as_str()?;
    parse(v).is_some().then(|| v.to_string())
}

/// When to check next, and the newest version known.
fn read(path: &PathBuf) -> Option<(u64, String)> {
    let v: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    Some((v["next_check"].as_u64()?, v["latest"].as_str()?.to_string()))
}

fn cache_path() -> Option<PathBuf> {
    let base = match std::env::var_os("B4AI_CACHE_DIR") {
        Some(d) => PathBuf::from(d),
        None => std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?
            .join("b4ai"),
    };
    Some(base.join("update-check.json"))
}

/// "1.2.3" → (1, 2, 3). Pre-releases ("1.2.3rc1") are not offered.
fn parse(v: &str) -> Option<(u64, u64, u64)> {
    let mut parts = v.trim().split('.').map(|p| p.parse::<u64>().ok());
    let version = (parts.next()??, parts.next()??, parts.next().unwrap_or(Some(0))?);
    parts.next().is_none().then_some(version)
}

fn is_newer(latest: &str, current: &str) -> bool {
    matches!((parse(latest), parse(current)), (Some(l), Some(c)) if l > c)
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        assert!(is_newer("0.1.4", "0.1.3") && is_newer("0.2.0", "0.1.9") && is_newer("1.0", "0.9.9"));
        assert!(!is_newer("0.1.3", "0.1.3") && !is_newer("0.1.2", "0.1.3"));
        assert!(!is_newer("0.2.0rc1", "0.1.3"), "pre-releases are not offered");
        assert!(!is_newer("", "0.1.3") && !is_newer("garbage", "0.1.3"));
    }

    #[test]
    fn reads_the_kept_answer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("update-check.json");
        let check = Check { path: Some(path.clone()) };
        assert_eq!(check.newer(), None, "nothing known yet");
        write(&path, now() + 100, "99.0.0".into());
        assert_eq!(check.newer().as_deref(), Some("99.0.0"));
        write(&path, now() + 100, CURRENT.into());
        assert_eq!(check.newer(), None, "nothing to say when up to date");
        assert!(agent_note("99.0.0").contains("uv tool install b4ai@latest"));
        assert!(terminal_note("99.0.0").contains("uv tool install b4ai@latest"));
    }
}
