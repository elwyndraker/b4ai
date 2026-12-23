//! Finding and starting a local Chromium, or attaching to a remote CDP endpoint.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::json;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};

use crate::Connection;

#[derive(Clone, Debug, Default)]
pub struct LaunchOptions {
    /// Path to a Chromium-family binary. Found automatically when `None`.
    pub executable: Option<PathBuf>,
    /// Extra command-line flags for the browser.
    pub extra_args: Vec<String>,
    /// Keep cookies and logins in this folder between runs. When `None`
    /// (the default) every run gets a fresh profile that is deleted after.
    pub profile_dir: Option<PathBuf>,
}

/// A running browser. Each launch gets a fresh, throwaway profile that is
/// deleted when the browser is dropped, so nothing persists between tasks.
pub struct Browser {
    pub conn: Connection,
    /// The browser's CDP address, for more connections to the same browser.
    pub ws_url: String,
    child: Option<Child>,
    stderr: Option<tokio::task::JoinHandle<()>>,
    _profile: Option<tempfile::TempDir>,
}

impl Drop for Browser {
    fn drop(&mut self) {
        if let Some(task) = self.stderr.take() {
            task.abort();
        }
    }
}

impl Browser {
    pub async fn launch(opts: LaunchOptions) -> Result<Self> {
        let exe = match opts.executable {
            Some(p) => p,
            None => find_chrome()
                .context("no browser found; run `b4ai setup` (or set B4AI_CHROME to a chrome/chromium binary)")?,
        };
        let (profile, profile_path) = match &opts.profile_dir {
            Some(dir) => {
                std::fs::create_dir_all(dir).with_context(|| format!("creating profile folder {}", dir.display()))?;
                (None, dir.clone())
            }
            None => {
                let t = tempfile::Builder::new().prefix("b4ai-profile-").tempdir()?;
                let p = t.path().to_path_buf();
                (Some(t), p)
            }
        };

        let mut cmd = Command::new(&exe);
        cmd.args([
            "--headless",
            "--remote-debugging-port=0",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-component-update",
            "--disable-default-apps",
            "--disable-extensions",
            "--disable-sync",
            "--disable-features=Translate,MediaRouter,OptimizationHints",
            "--mute-audio",
            "--hide-scrollbars",
            "--password-store=basic",
            "--window-size=1280,900",
        ]);
        if std::env::var_os("B4AI_NO_SANDBOX").is_some() {
            cmd.arg("--no-sandbox");
        }
        cmd.arg(format!("--user-data-dir={}", profile_path.display()));
        cmd.args(&opts.extra_args);
        cmd.arg("about:blank");
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);

        // A crashed page must not leave its memory (which can hold passwords)
        // in a core dump. Writing one also holds up the crash report for as
        // long as it takes. 1 byte, not 0: with 0, Linux still starts a
        // piped collector such as systemd-coredump.
        #[cfg(unix)]
        // SAFETY: setrlimit is async-signal-safe and touches no shared state.
        unsafe {
            cmd.pre_exec(|| {
                let none = libc::rlimit { rlim_cur: 1, rlim_max: 1 };
                libc::setrlimit(libc::RLIMIT_CORE, &none);
                Ok(())
            });
        }

        let mut child = cmd.spawn().with_context(|| format!("starting {}", exe.display()))?;
        let stderr = child.stderr.take().expect("stderr is piped");
        let mut lines = BufReader::new(stderr).lines();

        let ws_url = tokio::time::timeout(Duration::from_secs(30), async {
            while let Some(line) = lines.next_line().await? {
                if let Some(rest) = line.strip_prefix("DevTools listening on ") {
                    return Ok(rest.trim().to_string());
                }
            }
            bail!("browser exited before it was ready (try B4AI_NO_SANDBOX=1 if sandboxing is unavailable)")
        })
        .await
        .context("timed out waiting for the browser to start")??;

        // Keep draining stderr so the browser never blocks on a full pipe.
        let stderr = tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });

        let conn = Connection::connect(&ws_url).await?;
        Ok(Self { conn, ws_url, child: Some(child), stderr: Some(stderr), _profile: profile })
    }

    /// Attach to a browser that is already running (a remote Chromium,
    /// Lightpanda, or a cloud browser) by its CDP websocket URL.
    pub async fn connect(ws_url: &str) -> Result<Self> {
        Ok(Self {
            conn: Connection::connect(ws_url).await?,
            ws_url: ws_url.into(),
            child: None,
            stderr: None,
            _profile: None,
        })
    }

    pub async fn close(mut self) {
        // An attached browser belongs to its owner. Only stop processes we launched.
        if self.child.is_some() && !self.conn.is_closed() {
            let _ =
                tokio::time::timeout(Duration::from_secs(3), self.conn.call(None, "Browser.close", json!({}))).await;
        }
        self.conn.shutdown().await;
        if let Some(child) = self.child.as_mut()
            && tokio::time::timeout(Duration::from_secs(3), child.wait()).await.is_err()
        {
            let _ = child.kill().await;
        }
        if let Some(task) = self.stderr.take() {
            task.abort();
            let _ = task.await;
        }
    }
}

/// Look for a Chromium-family browser: `$B4AI_CHROME`, then the one `b4ai setup`
/// downloaded, then `$PATH`, then browsers downloaded by Playwright.
pub fn find_chrome() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("B4AI_CHROME") {
        return Some(PathBuf::from(p));
    }
    if let Some(own) = browsers_dir().and_then(|d| newest_installed(&d)) {
        return Some(own);
    }
    let names = ["chrome-headless-shell", "chromium", "chromium-browser", "google-chrome-stable", "google-chrome"];
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            for name in names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    let mac = Path::new("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome");
    if mac.is_file() {
        return Some(mac.to_path_buf());
    }
    let cache = dirs_home()?.join(".cache/ms-playwright");
    // Prefer the lighter headless shell, newest version first.
    newest_in(&cache, "chromium_headless_shell-", "chrome-headless-shell-linux64/chrome-headless-shell")
        .or_else(|| newest_in(&cache, "chromium-", "chrome-linux64/chrome"))
}

/// Where `b4ai setup` keeps the browsers it downloads: `$B4AI_CACHE_DIR/browsers`,
/// else `$XDG_CACHE_HOME/b4ai/browsers`, else `~/.cache/b4ai/browsers`.
pub fn browsers_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("B4AI_CACHE_DIR") {
        return Some(PathBuf::from(dir).join("browsers"));
    }
    let base = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).or_else(|| Some(dirs_home()?.join(".cache")))?;
    Some(base.join("b4ai").join("browsers"))
}

/// The headless shell's file name on this system.
pub const HEADLESS_SHELL: &str = if cfg!(windows) { "chrome-headless-shell.exe" } else { "chrome-headless-shell" };

/// The newest `chrome-headless-shell-<version>/<platform folder>/chrome-headless-shell`
/// under `dir`.
fn newest_installed(dir: &Path) -> Option<PathBuf> {
    let mut found: Vec<(Vec<u32>, PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let version = name
                .strip_prefix("chrome-headless-shell-")?
                .split('.')
                .map(|n| n.parse().ok())
                .collect::<Option<Vec<u32>>>()?;
            let bin = std::fs::read_dir(e.path())
                .ok()?
                .filter_map(|p| p.ok())
                .map(|p| p.path().join(HEADLESS_SHELL))
                .find(|b| b.is_file())?;
            Some((version, bin))
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().next().map(|(_, p)| p)
}

fn dirs_home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn newest_in(cache: &Path, prefix: &str, rel: &str) -> Option<PathBuf> {
    let mut found: Vec<(u32, PathBuf)> = std::fs::read_dir(cache)
        .ok()?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let version: u32 = name.strip_prefix(prefix)?.parse().ok()?;
            let bin = e.path().join(rel);
            bin.is_file().then_some((version, bin))
        })
        .collect();
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    found.into_iter().next().map(|(_, p)| p)
}

#[cfg(test)]
mod find_tests {
    use super::*;

    #[test]
    fn picks_the_newest_downloaded_shell() {
        let dir = tempfile::tempdir().unwrap();
        for v in ["9.0.1.2", "159.0.8154.6", "120.0.1.1", "not-a-version"] {
            let bin = dir.path().join(format!("chrome-headless-shell-{v}")).join("chrome-headless-shell-linux64");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join(HEADLESS_SHELL), "").unwrap();
        }
        let found = newest_installed(dir.path()).unwrap();
        assert!(found.to_string_lossy().contains("chrome-headless-shell-159.0.8154.6"), "{found:?}");
        assert!(newest_installed(&dir.path().join("missing")).is_none());
    }
}
