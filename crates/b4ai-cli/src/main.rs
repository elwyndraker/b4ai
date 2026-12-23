/// Print a line; a closed pipe (`b4ai log | head`) is not an error.
macro_rules! say {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout(), $($arg)*);
    }};
}

mod agent;
mod bench;
mod http;
mod identity;
mod logins;
mod mcp;
mod repl;
mod script;
mod serve;
mod setup;
mod update;
mod wallet;

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use b4ai_cdp::LaunchOptions;
use b4ai_chromium::{ChromiumBackend, Config, SharedBrowser};
use b4ai_core::{Action, Mode, Session};
use b4ai_guard::{
    AllowAll, Approver, AuditLog, Chain, CommandApprover, Guard, Guarded, NoHuman, Policy, TerminalApprover,
};
use b4ai_wallet::{AgentWallet, Keystore};
use clap::{Args, Parser, Subcommand};

/// A headless browser built for AI agents.
#[derive(Parser)]
#[command(
    name = "b4ai",
    version,
    after_help = "Try b4ai guide for examples, interactive commands and MCP tools. Use b4ai help <command> for details."
)]
struct Cli {
    #[command(flatten)]
    browser: BrowserArgs,
    #[command(subcommand)]
    command: Command,
}

#[derive(Args, Clone)]
pub struct BrowserArgs {
    /// Path to a Chromium binary (default: found automatically, or $B4AI_CHROME).
    #[arg(long, global = true)]
    chrome: Option<PathBuf>,
    /// Drive an already-running CDP browser instead of launching one
    /// (e.g. ws://127.0.0.1:9222/devtools/browser/...).
    #[arg(long, global = true)]
    connect: Option<String>,
    /// Size limit for one snapshot, in characters.
    #[arg(long, global = true, default_value_t = 24_000)]
    max_chars: usize,
    /// Don't block ads and trackers.
    #[arg(long, global = true)]
    no_block: bool,
    /// Leave cookie banners alone instead of rejecting optional cookies.
    #[arg(long, global = true)]
    no_cookie_reject: bool,
    /// Safety policy file (default: ~/.config/b4ai/policy.toml if it exists).
    #[arg(long, global = true)]
    policy: Option<PathBuf>,
    /// Only allow these sites (and their subdomains). Repeatable.
    #[arg(long = "allow-domain", global = true, value_name = "DOMAIN")]
    allow_domains: Vec<String>,
    /// Never allow these sites (and their subdomains). Repeatable.
    #[arg(long = "block-domain", global = true, value_name = "DOMAIN")]
    block_domains: Vec<String>,
    /// Command that asks a person to approve sensitive actions; exit code 0
    /// means yes. The question is in $B4AI_APPROVAL. Example:
    /// 'zenity --question --text "$B4AI_APPROVAL"'
    #[arg(long, global = true, value_name = "COMMAND")]
    approve_cmd: Option<String>,
    /// Approve every sensitive action without asking. Only for fully trusted
    /// automation.
    #[arg(long, global = true)]
    approve_all: bool,
    /// Keep cookies and logins in this folder between runs (default: a fresh
    /// profile every run).
    #[arg(long, global = true, value_name = "DIR")]
    profile: Option<PathBuf>,
    /// Only let the agent use the saved logins for these sites (instead of
    /// the policy file's [logins] list). Repeatable.
    #[arg(long = "use-login", global = true, value_name = "SITE")]
    use_logins: Vec<String>,
    /// Don't write the activity log.
    #[arg(long, global = true)]
    no_log: bool,
    /// Don't offer the agent's crypto wallet to pages, and don't pay for pages.
    #[arg(long, global = true)]
    no_wallet: bool,
    /// Collect console messages on every site. They are always collected on
    /// local addresses (localhost, 127.0.0.1, private networks).
    #[arg(long, global = true)]
    dev: bool,
    /// Don't sign requests with the agent's identity (`b4ai identity`).
    #[arg(long, global = true)]
    no_identity: bool,
    /// Ask through the fallback (the AI app's own prompt) before
    /// `--approve-cmd`. Set by the MCP server.
    #[arg(skip)]
    client_asks_first: bool,
    /// Open sessions in this browser instead of one of their own.
    #[arg(skip)]
    shared: Option<Arc<SharedBrowser>>,
}

/// One activity log per run, shared by the browser guard and the wallet.
fn audit_log(policy: &Policy) -> Option<Arc<AuditLog>> {
    static LOG: OnceLock<Option<Arc<AuditLog>>> = OnceLock::new();
    LOG.get_or_init(|| {
        policy
            .log
            .enabled
            .then(|| {
                AuditLog::open(policy.log.keep_days).map_err(|e| eprintln!("b4ai: activity log is off: {e:#}")).ok()
            })
            .flatten()
            .map(Arc::new)
    })
    .clone()
}

impl BrowserArgs {
    fn launch_options(&self) -> LaunchOptions {
        LaunchOptions { executable: self.chrome.clone(), profile_dir: self.profile.clone(), ..Default::default() }
    }

    /// From now on, sessions share one browser (but not cookies or tabs).
    pub fn share(&mut self) -> Arc<SharedBrowser> {
        let shared = SharedBrowser::new(self.launch_options(), self.connect.clone());
        self.shared = Some(shared.clone());
        shared
    }

    /// The policy file plus command-line overrides.
    pub fn policy(&self) -> Result<Policy> {
        let mut p = Policy::load(self.policy.as_deref())?;
        p.domains.allow.extend(self.allow_domains.iter().cloned());
        p.domains.block.extend(self.block_domains.iter().cloned());
        if self.no_log {
            p.log.enabled = false;
        }
        if !self.use_logins.is_empty() {
            p.logins.allow = self.use_logins.clone();
        }
        Ok(p)
    }

    /// How to ask a person: `--approve-all`, else `--approve-cmd`, else `fallback`.
    pub fn approver(&self, fallback: Arc<dyn Approver>) -> Arc<dyn Approver> {
        if self.approve_all {
            return Arc::new(AllowAll);
        }
        self.human(fallback)
    }

    /// A way to reach a real person. `--approve-all` does NOT apply here:
    /// the wallet always asks someone (apart from small x402 payments
    /// within the user's limits).
    pub fn human(&self, fallback: Arc<dyn Approver>) -> Arc<dyn Approver> {
        let Some(cmd) = &self.approve_cmd else { return fallback };
        let cmd: Arc<dyn Approver> =
            Arc::new(CommandApprover { command: cmd.clone(), timeout: Duration::from_secs(600) });
        // Each one passes to the next only when it cannot ask anyone.
        Arc::new(Chain(if self.client_asks_first { vec![fallback, cmd] } else { vec![cmd, fallback] }))
    }

    /// The agent's wallet, if the user has made one.
    pub fn wallet(&self, ask: Arc<dyn Approver>) -> Result<Option<Arc<AgentWallet>>> {
        if self.no_wallet {
            return Ok(None);
        }
        let keystore = Keystore::open()?;
        if keystore.list()?.is_empty() {
            return Ok(None);
        }
        let policy = self.policy()?;
        let w = Arc::new(AgentWallet::new(policy.wallet.clone(), keystore, self.human(ask), audit_log(&policy))?);
        w.preload();
        Ok(Some(w))
    }

    /// The agent's signed identity, if the user has made one. A key that
    /// can't be read is reported, and the browser runs without it.
    pub fn identity(&self) -> Option<Arc<dyn b4ai_core::RequestSigner>> {
        if self.no_identity {
            return None;
        }
        let id = b4ai_vault::identity::Identity::open().ok().filter(|id| id.exists())?;
        match id.load() {
            Ok(signer) => Some(Arc::new(signer)),
            Err(e) => {
                eprintln!("b4ai: not signing requests: {e:#}");
                None
            }
        }
    }

    pub fn config(&self, policy: &Policy, wallet: Option<Arc<AgentWallet>>) -> Config {
        Config {
            block_ads: !self.no_block,
            reject_cookies: !self.no_cookie_reject,
            domains: Some(Arc::new(policy.domains.clone())),
            wallet: wallet.map(|w| w as Arc<dyn b4ai_core::WalletProvider>),
            dev: self.dev,
            identity: self.identity(),
        }
    }

    /// Start the browser. `ask` is how to reach a person for approvals.
    pub async fn start(&self, ask: Arc<dyn Approver>) -> Result<Guarded<ChromiumBackend>> {
        let wallet = self.wallet(ask.clone())?;
        self.start_with(ask, wallet).await
    }

    pub async fn start_with(
        &self,
        ask: Arc<dyn Approver>,
        wallet: Option<Arc<AgentWallet>>,
    ) -> Result<Guarded<ChromiumBackend>> {
        let policy = self.policy()?;
        let cfg = self.config(&policy, wallet);
        let backend = match (&self.shared, &self.connect) {
            (Some(shared), _) => shared.session(cfg).await?,
            (None, Some(ws)) => ChromiumBackend::connect(ws, cfg).await?,
            (None, None) => ChromiumBackend::launch(self.launch_options(), cfg).await?,
        };
        let mut session = Session::new(backend);
        session.max_chars = self.max_chars;
        let audit = audit_log(&policy);
        Ok(Guarded::new(session, Guard::with_log(policy, self.approver(ask), audit)))
    }
}

#[derive(Subcommand)]
enum Command {
    /// Show command examples, interactive actions and the complete MCP tool list.
    Guide,
    /// Open a page and print its snapshot.
    Open {
        url: String,
        /// auto (choose from page content), full, act (only things to click and type into), read (main text) or
        /// extract (tables, lists and structured data as JSON).
        #[arg(long, default_value = "full")]
        mode: Mode,
    },
    /// Browse interactively. Type help for snapshots, batches, waits and other actions.
    Repl {
        /// Page to open first.
        url: Option<String>,
    },
    /// Run as an MCP server (for Claude, Cursor and others): over stdio, or
    /// over HTTP with --port, with a separate session for every client.
    Mcp {
        /// Serve http://127.0.0.1:PORT/mcp instead of stdio.
        #[arg(long)]
        port: Option<u16>,
        /// Address to listen on. Anything but this computer needs $B4AI_TOKEN.
        #[arg(long, default_value = "127.0.0.1", requires = "port")]
        host: std::net::IpAddr,
        /// Most sessions open at once.
        #[arg(long, default_value_t = 16, requires = "port")]
        max_sessions: usize,
    },
    /// Do a task with the built-in agent (Claude). Needs $ANTHROPIC_API_KEY
    /// or a sign-in with `ant auth login`; the API is billed by Anthropic.
    Agent {
        /// What to do, in plain words.
        task: String,
        #[arg(long, default_value = agent::DEFAULT_MODEL)]
        model: String,
        /// Stop after this many replies from the model.
        #[arg(long, default_value_t = 50)]
        max_turns: usize,
        /// Save the steps as a script when the task is done.
        #[arg(long, value_name = "NAME")]
        save: Option<String>,
    },
    /// Repeat a saved script without an AI, and print the final page.
    Run {
        /// A script file, or the name of a saved script.
        script: String,
        /// A value the script needs. Repeatable.
        #[arg(long = "var", value_name = "NAME=VALUE")]
        vars: Vec<String>,
        /// How to print the final page: auto, full, act, read or extract.
        #[arg(long, default_value = "full")]
        mode: Mode,
    },
    /// Start a browser that Puppeteer and Playwright scripts can connect to.
    /// Ads and blocked sites stay blocked, but nobody is asked for approval.
    Serve {
        /// Port for http://127.0.0.1:PORT.
        #[arg(long, default_value_t = 9222)]
        port: u16,
    },
    /// Compare token cost against raw HTML, page text and an accessibility tree
    /// (and, optionally, Playwright MCP and Obscura).
    Bench {
        /// Pages to test.
        urls: Vec<String>,
        /// File with one URL per line.
        #[arg(long)]
        file: Option<PathBuf>,
        /// Also run the real Playwright MCP server (needs Node.js / npx) and
        /// compare against what it returns.
        #[arg(long)]
        playwright: bool,
        /// Also run Obscura's MCP server (path to its `obscura` binary) and
        /// compare load time, memory and tokens.
        #[arg(long, value_name = "PATH")]
        obscura: Option<PathBuf>,
    },
    /// Get a browser and connect b4AI to your AI apps (Claude Code, Claude
    /// Desktop, Cursor, VS Code, Windsurf, Gemini CLI, Codex).
    Setup {
        /// Only these apps: claude-code, claude-desktop, cursor, vscode,
        /// windsurf, gemini, codex. Default: every one installed.
        apps: Vec<String>,
        /// Show what would change without downloading or changing anything.
        #[arg(long)]
        dry_run: bool,
        /// Don't use desktop pop-ups for approvals.
        #[arg(long)]
        no_popup: bool,
        /// Don't download a browser, even if none is found.
        #[arg(long)]
        skip_browser: bool,
    },
    /// Download Google's headless Chrome for b4AI (also done by `b4ai setup`).
    InstallBrowser,
    /// Check the browser, policy, cached filters and MCP setup without changing configuration.
    Doctor,
    /// Upgrade a uv tool installation to the latest b4AI release.
    Update,
    /// Show the safety policy in use, or create a policy file.
    Policy {
        #[command(subcommand)]
        action: Option<PolicyAction>,
    },
    /// Save the logins the agent may use: b4AI types the password itself,
    /// so the AI never sees it.
    Logins {
        #[command(subcommand)]
        action: logins::LoginsAction,
    },
    /// The agent's signed identity (Web Bot Auth): sites can check which
    /// agent is visiting.
    Identity {
        #[command(subcommand)]
        action: identity::IdentityAction,
    },
    /// Manage the agent's crypto wallets (EVM and Solana).
    Wallet {
        #[command(subcommand)]
        action: wallet::WalletAction,
    },
    /// Ask PyPI for the newest version (run in the background, once a day).
    #[command(hide = true)]
    UpdateCheck,
    /// Show or delete the local activity log.
    Log {
        #[command(subcommand)]
        action: Option<LogAction>,
        /// How many days back to show.
        #[arg(long, default_value_t = 7)]
        days: u32,
    },
}

#[derive(Subcommand)]
enum PolicyAction {
    /// Write a commented policy file with the default settings.
    Init {
        /// Replace an existing file.
        #[arg(long)]
        force: bool,
    },
}

#[derive(Subcommand)]
enum LogAction {
    /// Delete the whole log and its key.
    Wipe,
}

#[tokio::main]
async fn main() {
    use std::io::IsTerminal;
    let cli = Cli::parse();
    // A note about a newer version, after the command, for a person at a
    // terminal. `b4ai mcp` tells the AI instead (see mcp.rs).
    let check = (update::enabled()
        && !matches!(
            cli.command,
            Command::Guide
                | Command::Mcp { .. }
                | Command::Agent { .. }
                | Command::UpdateCheck
                | Command::Doctor
                | Command::Update
        )
        && std::io::stderr().is_terminal())
    .then(update::start);
    let result = run(cli).await;
    if let Err(e) = &result {
        eprintln!("error: {e:#}");
    }
    if let Some(latest) = check.and_then(|c| c.newer()) {
        eprintln!("\n{}", update::terminal_note(&latest));
    }
    if result.is_err() {
        std::process::exit(1);
    }
}

async fn run(cli: Cli) -> Result<()> {
    let b = &cli.browser;
    match cli.command {
        Command::Guide => {
            use clap::CommandFactory;
            say!("{}", Cli::command().render_help());
            say!(
                "\nExamples\n  b4ai setup --dry-run\n  b4ai doctor\n  b4ai help wallet\n  b4ai open https://example.org --mode auto\n  b4ai repl https://example.org\n\nInteractive {}",
                repl::HELP
            );
            say!("\nMCP tools");
            for tool in mcp::tools().as_array().unwrap() {
                say!("  {}  {}", tool["name"].as_str().unwrap(), tool["description"].as_str().unwrap());
            }
            say!("\nFull documentation https://docs.b4ai.xyz/");
            Ok(())
        }
        Command::Open { url, mode } => {
            let mut s = b.start(Arc::new(TerminalApprover)).await?;
            s.session.set_mode(mode);
            let result = s.act(Action::Navigate { url }).await;
            s.session.backend.close().await;
            let output = result?;
            let snapshot =
                output.strip_prefix("opened ").and_then(|s| s.split_once('\n')).map(|(_, s)| s).unwrap_or(&output);
            say!("{}", snapshot.trim_end());
            Ok(())
        }
        Command::Repl { url } => repl::run(b, url).await,
        Command::Mcp { port: None, .. } => mcp::run(cli.browser).await,
        Command::Mcp { port: Some(port), host, max_sessions } => http::run(cli.browser, host, port, max_sessions).await,
        Command::Agent { task, model, max_turns, save } => agent::run(cli.browser, task, model, max_turns, save).await,
        Command::Serve { port } => serve::run(b, port).await,
        Command::Run { script, vars, mode } => {
            let script = script::load_any(&script)?;
            let vars = script::parse_vars(&vars)?;
            let mut s = b.start(Arc::new(TerminalApprover)).await?;
            let result = async {
                script::run(&mut s, &script, &vars, b4ai_vault::passphrase).await?;
                s.observe(mode).await
            }
            .await;
            s.session.backend.close().await;
            say!("{}", result?.trim_end());
            Ok(())
        }
        Command::Bench { urls, file, playwright, obscura } => bench::run(b, urls, file, playwright, obscura).await,
        Command::Setup { apps, dry_run, no_popup, skip_browser } => {
            setup::run(b, setup::Options { apps, dry_run, no_popup, skip_browser }).await
        }
        Command::Doctor => setup::doctor(b).await,
        Command::Update => update::upgrade(),
        Command::InstallBrowser => {
            let path = setup::install_browser().await?;
            say!("{}", path.display());
            Ok(())
        }
        Command::Policy { action } => policy_cmd(b, action),
        Command::Log { action, days } => log_cmd(b, action, days),
        Command::Logins { action } => logins::run(b, action),
        Command::Wallet { action } => wallet::run(b, action).await,
        Command::Identity { action } => identity::run(action).await,
        Command::UpdateCheck => {
            update::run_check().await;
            Ok(())
        }
    }
}

fn policy_cmd(b: &BrowserArgs, action: Option<PolicyAction>) -> Result<()> {
    if let Some(PolicyAction::Init { force }) = action {
        let path = match &b.policy {
            Some(p) => p.clone(),
            None => Policy::default_path().context("cannot find a config directory (set B4AI_CONFIG_DIR)")?,
        };
        if path.exists() && !force {
            bail!("{} already exists (use --force to replace it)", path.display());
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, b4ai_guard::DEFAULT_POLICY_TOML)?;
        say!("wrote {}", path.display());
        return Ok(());
    }
    let file = b.policy.clone().or_else(|| Policy::default_path().filter(|p| p.is_file()));
    let p = b.policy()?;
    let list = |v: Vec<&str>, empty: &str| if v.is_empty() { empty.to_string() } else { v.join(", ") };
    match &file {
        Some(f) => say!("policy file: {}", f.display()),
        None => say!("policy file: none (built-in defaults; `b4ai policy init` writes one)"),
    }
    say!("ask a person before: {}", list(p.approval.ask.iter().map(|c| c.key()).collect(), "nothing"));
    let fallback = match p.approval.when_unavailable {
        b4ai_guard::WhenUnavailable::Deny => "deny",
        b4ai_guard::WhenUnavailable::Allow => "allow",
    };
    say!("when no one can be asked: {fallback}");
    say!("allowed sites: {}", list(p.domains.allow.iter().map(String::as_str).collect(), "any"));
    say!("blocked sites: {}", list(p.domains.block.iter().map(String::as_str).collect(), "none"));
    say!("hidden from the AI: {}", list(p.privacy.redact.iter().map(|k| k.key()).collect(), "nothing"));
    say!("injection warnings: {}", if p.privacy.injection_warnings { "on" } else { "off" });
    let logins = if p.logins.allow.iter().any(|s| s.trim() == "*") {
        "all of them".to_string()
    } else {
        list(p.logins.allow.iter().map(String::as_str).collect(), "none")
    };
    say!("saved logins the agent may use: {logins}");
    if p.log.enabled {
        let dir = b4ai_guard::data_dir().map(|d| d.join("audit").display().to_string()).unwrap_or_default();
        say!("activity log: on, kept {} days, in {dir}", p.log.keep_days);
    } else {
        say!("activity log: off");
    }
    Ok(())
}

fn log_cmd(b: &BrowserArgs, action: Option<LogAction>, days: u32) -> Result<()> {
    if let Some(LogAction::Wipe) = action {
        let n = AuditLog::wipe()?;
        say!("deleted the activity log ({n} day file{}) and its key", if n == 1 { "" } else { "s" });
        return Ok(());
    }
    let keep = b.policy()?.log.keep_days;
    let log = AuditLog::open(keep)?;
    let (entries, unreadable) = log.read(days)?;
    if entries.is_empty() {
        say!("no activity in the last {days} day{}", if days == 1 { "" } else { "s" });
    }
    for e in &entries {
        say!("{}", e.line());
    }
    if unreadable > 0 {
        say!("({unreadable} entries could not be read: written with another key, or changed)");
    }
    Ok(())
}

/// For commands that never need a person (benchmarks).
pub fn no_human() -> Arc<dyn Approver> {
    Arc::new(NoHuman)
}

/// Settings for tests: no log, no ad lists, no wallet, nobody to ask.
#[cfg(test)]
pub fn test_args() -> Option<BrowserArgs> {
    b4ai_cdp::find_chrome()?;
    let cli = Cli::parse_from(["b4ai", "--no-log", "--no-block", "--no-wallet", "--no-identity", "guide"]);
    Some(cli.browser)
}
