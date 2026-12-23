//! Chromium backend: drives tabs and their embedded frames over CDP and
//! implements [`Backend`].

mod devlog;
mod events;
mod keys;
mod recovery;
mod served;
mod shared;
use recovery::Source;

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use b4ai_blocklist::Blocker;
use b4ai_cdp::{Browser, Connection, LaunchOptions};
use b4ai_core::{
    Action, ActionFacts, Backend, LoginForm, Mode, RequestSigner, Screenshots, ScrollDir, ShotOptions, Snapshot,
    WalletProvider, normalize_url,
};
use b4ai_guard::DomainRules;
use base64::Engine as _;
use serde::Deserialize;
use serde_json::{Value, json};

pub use devlog::Level;
use events::{FRAME_ID_RANGE, Hooks, SessInfo, Shared, Tab, WalletHook};
pub use served::Served;
pub use shared::SharedBrowser;

const AGENT_JS: &str = include_str!("agent.js");
const WORLD_NAME: &str = "__b4ai_agent";
/// Requests running longer than this are treated as long-polling and ignored
/// when deciding whether the page is ready.
const LONG_REQUEST: Duration = Duration::from_secs(10);
/// A loaded page whose DOM has not changed for this long is ready, even with
/// requests still open...
const CONTENT_STABLE_FOR: Duration = Duration::from_secs(2);
/// ...but not before this much time has passed, so a page showing a spinner
/// while it waits for slow data is not taken for the finished page.
const CONTENT_STABLE_AFTER: Duration = Duration::from_secs(3);
/// How deep to follow frames inside frames.
const MAX_FRAME_DEPTH: usize = 3;

/// What the browser does on the agent's behalf.
#[derive(Clone)]
pub struct Config {
    /// Block ads and trackers, and hide annoyances, using filter lists.
    pub block_ads: bool,
    /// Reject optional cookies on cookie banners.
    pub reject_cookies: bool,
    /// Sites pages may be loaded from. Enforced on every page load,
    /// including redirects, form posts and script navigation.
    pub domains: Option<Arc<DomainRules>>,
    /// The agent's wallet, offered to web3 apps and used to pay for pages
    /// that ask for payment (x402).
    pub wallet: Option<Arc<dyn WalletProvider>>,
    /// Collect console messages on every site, not only local addresses.
    pub dev: bool,
    /// Sign every request with the agent's identity (Web Bot Auth), so
    /// sites can check which agent sent it.
    pub identity: Option<Arc<dyn RequestSigner>>,
}

impl Default for Config {
    fn default() -> Self {
        Self { block_ads: true, reject_cookies: true, domains: None, wallet: None, dev: false, identity: None }
    }
}

pub struct ChromiumBackend {
    browser: Option<Browser>,
    event_task: events::EventLoop,
    source: Source,
    /// Our own cookies and storage inside a browser shared with other
    /// sessions. `None`: the browser is ours alone.
    context: Option<String>,
    revision: u64,
    recovery: Option<&'static str>,
    conn: Connection,
    shared: Arc<Mutex<Shared>>,
    cfg: Config,
    blocker: Option<Arc<Blocker>>,
    hooks: Arc<Hooks>,
}

/// One frame's part of a snapshot, as returned by agent.js.
#[derive(Deserialize, Default)]
struct Part {
    url: String,
    title: String,
    body: String,
    elements: usize,
    hidden_removed: usize,
    truncated: bool,
    #[serde(default)]
    notices: Vec<String>,
}

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

impl ChromiumBackend {
    /// Start a fresh local browser with a throwaway profile.
    pub async fn launch(opts: LaunchOptions, cfg: Config) -> Result<Self> {
        let (browser, blocker) = tokio::join!(Browser::launch(opts.clone()), load_blocker(&cfg));
        Self::attach(browser?, cfg, blocker, Source::Local(opts), false).await
    }

    /// Start a browser with a ready-made blocker (for tests and embedding).
    pub async fn launch_with_blocker(opts: LaunchOptions, cfg: Config, blocker: Option<Blocker>) -> Result<Self> {
        Self::attach(Browser::launch(opts.clone()).await?, cfg, blocker.map(Arc::new), Source::Local(opts), false).await
    }

    /// Drive an already-running CDP browser (remote Chromium, Lightpanda...).
    pub async fn connect(ws_url: &str, cfg: Config) -> Result<Self> {
        let (browser, blocker) = tokio::join!(Browser::connect(ws_url), load_blocker(&cfg));
        Self::attach(browser?, cfg, blocker, Source::Remote(ws_url.to_owned()), false).await
    }

    async fn attach(
        browser: Browser,
        cfg: Config,
        blocker: Option<Arc<Blocker>>,
        source: Source,
        fresh: bool,
    ) -> Result<Self> {
        let conn = browser.conn.clone();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let domains = cfg.domains.clone().filter(|d| !d.is_empty());
        let wallet = cfg.wallet.clone().map(|provider| {
            // Unpredictable names, so pages can't guess them in advance.
            let nanos =
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
            let tag = format!("{:x}{:x}", nanos, std::process::id());
            WalletHook { provider, binding: format!("__b4aiw_{tag}"), resolve: format!("__b4air_{tag}") }
        });
        let hooks = Arc::new(Hooks {
            blocker: blocker.clone(),
            domains,
            wallet,
            signer: cfg.identity.clone(),
            every_tab: false,
        });
        let event_task = events::spawn(conn.clone(), shared.clone(), hooks.clone());
        let mut backend = Self {
            context: None,
            browser: Some(browser),
            conn: conn.clone(),
            shared,
            cfg,
            blocker,
            hooks,
            event_task,
            source,
            revision: 0,
            recovery: None,
        };
        conn.call(None, "Target.setDiscoverTargets", json!({ "discover": true })).await?;
        if matches!(backend.source, Source::Shared(_)) {
            // Thrown away, with its tabs and cookies, when we disconnect.
            let c = backend.conn.call(None, "Target.createBrowserContext", json!({ "disposeOnDetach": true })).await?;
            let id = c["browserContextId"].as_str().context("createBrowserContext returned no id")?.to_string();
            backend.context = Some(id);
        }
        // Agents don't download files unless that is added deliberately.
        let mut deny = json!({ "behavior": "deny" });
        if let Some(c) = &backend.context {
            deny["browserContextId"] = json!(c);
        }
        let _ = backend.conn.call(None, "Browser.setDownloadBehavior", deny).await;

        let targets = backend.conn.call(None, "Target.getTargets", json!({})).await?;
        let existing = targets["targetInfos"]
            .as_array()
            .and_then(|t| {
                t.iter().find(|t| {
                    t["type"] == "page"
                        && backend.context.is_none()
                        && (!fresh || t["url"] == "about:blank" && matches!(backend.source, Source::Local(_)))
                })
            })
            .and_then(|t| t["targetId"].as_str())
            .map(String::from);
        let target = match existing {
            Some(id) => id,
            None => backend.new_target().await?,
        };
        backend.attach_tab(&target).await?;
        Ok(backend)
    }

    pub async fn close(mut self) {
        self.event_task.shutdown().await;
        if let Some(c) = &self.context
            && !self.conn.is_closed()
        {
            let dispose = self.conn.call(None, "Target.disposeBrowserContext", json!({ "browserContextId": c }));
            let _ = tokio::time::timeout(Duration::from_secs(3), dispose).await;
        }
        if let Some(b) = self.browser.take() {
            b.close().await;
        }
    }

    async fn new_target(&self) -> Result<String> {
        let mut params = json!({ "url": "about:blank" });
        if let Some(c) = &self.context {
            params["browserContextId"] = json!(c);
        }
        let t = self.conn.call(None, "Target.createTarget", params).await?;
        Ok(t["targetId"].as_str().context("createTarget returned no id")?.to_string())
    }

    /// Attach to a page target and make it the current tab.
    async fn attach_tab(&self, target_id: &str) -> Result<()> {
        let attached =
            self.conn.call(None, "Target.attachToTarget", json!({ "targetId": target_id, "flatten": true })).await?;
        let session = attached["sessionId"].as_str().context("attachToTarget returned no session")?.to_string();
        {
            let mut st = self.shared.lock().unwrap();
            st.sessions.insert(session.clone(), SessInfo::new(target_id));
            st.tabs.push(Tab::new(target_id, &session, self.cfg.dev));
            st.current = st.tabs.len() - 1;
        }
        events::init_session(&self.conn, &self.shared, &session, &self.hooks).await?;
        self.offer_wallet(&session).await
    }

    /// Put the wallet in every page of this tab (for web3 apps).
    async fn offer_wallet(&self, session: &str) -> Result<()> {
        let Some(w) = &self.hooks.wallet else { return Ok(()) };
        let Some(script) = w.provider.page_script(&w.binding, &w.resolve) else { return Ok(()) };
        let s = Some(session);
        // Bindings are only installed in pages while the Runtime domain is on.
        self.conn.call(s, "Runtime.enable", json!({})).await?;
        self.conn.call(s, "Runtime.addBinding", json!({ "name": w.binding })).await?;
        self.conn.call(s, "Page.addScriptToEvaluateOnNewDocument", json!({ "source": script })).await?;
        Ok(())
    }

    /// If the page asked for payment (HTTP 402 / x402), pay within the
    /// user's limits (or with their approval) and load it again.
    async fn settle_payment(&self) -> Result<()> {
        let Some(w) = &self.hooks.wallet else { return Ok(()) };
        let Some(req) = self.shared.lock().unwrap().payment_required.take() else { return Ok(()) };
        match w.provider.pay_page(&req).await {
            Ok(Some(paid)) => {
                {
                    let mut st = self.shared.lock().unwrap();
                    st.pay_headers.insert(req.url.clone(), (paid.name, paid.value));
                    st.notices.push(paid.summary);
                }
                self.cdp("Page.navigate", json!({ "url": req.url })).await?;
                self.wait_ready(Duration::from_secs(20)).await;
            }
            Ok(None) => {}
            Err(e) => {
                self.shared.lock().unwrap().notices.push(format!("the page asks for payment, but it was not paid: {e}"))
            }
        }
        Ok(())
    }

    /// Poll a fixed predicate, with the deadline covering CDP calls as well as sleeps.
    pub async fn wait_for(&mut self, kind: &str, value: &str, timeout_ms: u64) -> Result<()> {
        anyhow::ensure!(
            matches!(kind, "visible" | "hidden" | "enabled" | "url" | "text"),
            "expected visible, hidden, enabled, url or text"
        );
        anyhow::ensure!(!value.trim().is_empty() && value.len() <= 4096, "wait value must be 1 to 4096 bytes");
        anyhow::ensure!((1..=60_000).contains(&timeout_ms), "timeout_ms must be 1 to 60000");
        self.before_action().await?;
        let expr = format!("__b4ai.matchesWait({}, {})", json!(kind), json!(value));
        tokio::time::timeout(Duration::from_millis(timeout_ms), async {
            loop {
                self.ensure_current()?;
                let result = self.eval(&expr).await?;
                if result == "invalid" {
                    bail!("invalid CSS selector");
                }
                if result == true {
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .with_context(|| format!("timed out after {timeout_ms} ms waiting for {kind}. Check the current snapshot"))?
    }

    /// Top-level session of the current tab, opening a tab if none is left.
    async fn top(&self) -> Result<String> {
        if let Some(t) = self.shared.lock().unwrap().current_tab() {
            return Ok(t.session.clone());
        }
        let target = self.new_target().await?;
        self.attach_tab(&target).await?;
        self.shared.lock().unwrap().current_tab().map(|t| t.session.clone()).context("no tab")
    }

    /// Top frame id of the current tab.
    async fn top_frame(&self) -> Result<String> {
        self.top().await?;
        self.shared.lock().unwrap().top_frame().context("tab has no frame yet")
    }

    fn session_of(&self, frame: &str) -> Result<String> {
        self.shared.lock().unwrap().frames.get(frame).map(|f| f.session.clone()).context("frame is gone")
    }

    /// Send a raw CDP command to the current tab.
    pub async fn cdp(&self, method: &str, params: Value) -> Result<Value> {
        let top = self.top().await?;
        self.conn.call(Some(&top), method, params).await
    }

    /// Our isolated world in a frame's current document: (context, id base).
    async fn world(&self, frame_id: &str) -> Result<(i64, u32)> {
        let (session, is_frame) = {
            let st = self.shared.lock().unwrap();
            let f = st.frames.get(frame_id).context("frame is gone")?;
            if let Some(ctx) = f.ctx {
                return Ok((ctx, f.base));
            }
            (f.session.clone(), f.parent.is_some())
        };
        let s = Some(session.as_str());
        let r = self
            .conn
            .call(
                s,
                "Page.createIsolatedWorld",
                json!({ "frameId": frame_id, "worldName": WORLD_NAME, "grantUniversalAccess": false }),
            )
            .await?;
        let ctx = r["executionContextId"].as_i64().context("createIsolatedWorld returned no context")?;
        let r = self.conn.call(s, "Runtime.evaluate", json!({ "expression": AGENT_JS, "contextId": ctx })).await?;
        if let Some(ex) = r.get("exceptionDetails") {
            bail!("agent script failed to load: {}", exception_message(ex));
        }
        let base = if is_frame {
            let mut st = self.shared.lock().unwrap();
            st.next_range += 1;
            let k = st.next_range;
            st.frame_ranges.insert(k, frame_id.to_string());
            k * FRAME_ID_RANGE
        } else {
            0
        };
        if base > 0 {
            self.conn
                .call(
                    s,
                    "Runtime.evaluate",
                    json!({ "expression": format!("__b4ai.nextId = {}", base + 1), "contextId": ctx }),
                )
                .await?;
        }
        if let Some(f) = self.shared.lock().unwrap().frames.get_mut(frame_id) {
            f.ctx = Some(ctx);
            f.base = base;
        }
        Ok((ctx, base))
    }

    /// Evaluate JavaScript in our isolated world in the current tab.
    pub async fn eval(&self, expression: &str) -> Result<Value> {
        let top = self.top_frame().await?;
        self.eval_in(&top, expression).await
    }

    /// Evaluate JavaScript in our isolated world in a given frame. Retries
    /// when a navigation destroyed the world mid-call.
    async fn eval_in(&self, frame: &str, expression: &str) -> Result<Value> {
        let mut last_err = None;
        for _ in 0..4 {
            let attempt = async {
                let (ctx, _) = self.world(frame).await?;
                let session = self.session_of(frame)?;
                self.conn
                    .call(
                        Some(&session),
                        "Runtime.evaluate",
                        json!({ "expression": expression, "contextId": ctx, "returnByValue": true, "awaitPromise": true }),
                    )
                    .await
            };
            match attempt.await {
                Ok(r) => {
                    if let Some(ex) = r.get("exceptionDetails") {
                        bail!("{}", exception_message(ex));
                    }
                    return Ok(r["result"]["value"].clone());
                }
                Err(e) if is_navigation_error(&e) => {
                    if let Some(f) = self.shared.lock().unwrap().frames.get_mut(frame) {
                        f.ctx = None;
                    }
                    last_err = Some(e);
                    tokio::time::sleep(Duration::from_millis(150)).await;
                }
                Err(e) => return Err(e),
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow!("page kept navigating")))
    }

    /// Frames of the current tab: the top frame first.
    fn tab_frames(&self) -> Vec<String> {
        let st = self.shared.lock().unwrap();
        let (Some(tab), Some(top)) = (st.current_tab(), st.top_frame()) else { return vec![] };
        let mut out = vec![top.clone()];
        out.extend(st.frames.iter().filter(|(k, f)| f.tab == tab.target_id && **k != top).map(|(k, _)| k.clone()));
        out
    }

    /// Wait until the current tab has settled: no network activity (in the
    /// page or its frames) and no DOM changes for a short while.
    pub async fn wait_ready(&self, max: Duration) -> bool {
        let start = Instant::now();
        tokio::time::sleep(Duration::from_millis(50)).await;
        loop {
            if self.needs_recovery() {
                return false;
            }
            let net_quiet_for = {
                let st = self.shared.lock().unwrap();
                let now = Instant::now();
                let tab = st.current_tab().map(|t| t.target_id.clone()).unwrap_or_default();
                let mut quiet = Some(Duration::MAX);
                for s in st.sessions.values().filter(|s| s.tab == tab) {
                    if s.inflight.values().any(|t| now.duration_since(*t) < LONG_REQUEST) {
                        quiet = None;
                        break;
                    }
                    if let (Some(q), Some(last)) = (quiet, s.last_network) {
                        quiet = Some(q.min(now.duration_since(last)));
                    }
                }
                quiet
            };
            // How long since the DOM last changed; 0 while the document is
            // still being read in. Not waiting for `load`: a stalled image or
            // frame would hold that back forever. Asked every round, so the
            // agent script (and its change watcher) loads early in the page.
            let state = self
                .eval(
                    "(() => { const n = performance.getEntriesByType('navigation')[0]; \
                     return [document.readyState, document.readyState === 'loading' ? 0 : __b4ai.quietFor(), \
                     n && n.loadEventEnd > 0 ? performance.now() - n.loadEventEnd : null]; })()",
                )
                .await
                .unwrap_or_default();
            let dom = state[1].as_f64().unwrap_or(0.0);
            // The load event has fired during this wait: every image, frame
            // and script the new document asked for has arrived. A document
            // that loaded before (typing, a click that fetches after a delay)
            // doesn't count: there the usual quiet times apply.
            let loaded = state[0] == "complete"
                && state[2].as_f64().is_some_and(|age| age <= start.elapsed().as_millis() as f64);
            // Give short timers (menus, toasts, re-renders) a chance to run,
            // and let a run of wallet requests finish.
            let wallet_quiet = {
                let st = self.shared.lock().unwrap();
                st.wallet_busy == 0 && st.wallet_last.is_none_or(|t| t.elapsed() >= Duration::from_millis(500))
            };
            let reason = match net_quiet_for {
                // Nothing was fetched since the action (or in the moment
                // before it): only scripts already on the page can change it.
                Some(q)
                    if q >= start.elapsed() + Duration::from_millis(100)
                        && dom >= 200.0
                        && start.elapsed() >= Duration::from_millis(250) =>
                {
                    Some("no requests")
                }
                Some(q)
                    if q >= Duration::from_millis(400)
                        && dom >= 300.0
                        && start.elapsed() >= Duration::from_millis(350) =>
                {
                    Some("settled")
                }
                // Fully loaded and quiet: requests chained after the load
                // event start within a few frames, so a shorter wait is enough.
                Some(q)
                    if loaded
                        && q >= Duration::from_millis(200)
                        && dom >= 200.0
                        && start.elapsed() >= Duration::from_millis(250) =>
                {
                    Some("loaded")
                }
                // Pages that animate forever never go fully quiet: accept a
                // long network silence instead.
                Some(q) if q >= Duration::from_millis(1500) && start.elapsed() >= Duration::from_secs(2) => {
                    Some("network silent")
                }
                // Pages that keep a request open (stalled APIs, analytics,
                // challenge frames): once the page has been read in and its
                // content has stopped changing for a while, it is ready.
                _ if dom >= CONTENT_STABLE_FOR.as_millis() as f64 && start.elapsed() >= CONTENT_STABLE_AFTER => {
                    Some("content stable")
                }
                _ => None,
            };
            if let Some(reason) = reason.filter(|_| wallet_quiet) {
                debug(&format!("page ready after {}ms ({reason})", start.elapsed().as_millis()));
                return true;
            }
            // A person may be looking at a wallet request; wait for them
            // (up to 15 minutes) rather than report a half-finished page.
            let wallet_busy = self.shared.lock().unwrap().wallet_busy > 0;
            if start.elapsed() >= max && !(wallet_busy && start.elapsed() < Duration::from_secs(900)) {
                let mut st = self.shared.lock().unwrap();
                let warning =
                    "page readiness timed out, content may be incomplete. Check the result before repeating an action.";
                if !st.notices.iter().any(|n| n == warning) {
                    st.notices.push(warning.into());
                }
                return false;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Before opening `url`: start a fresh page log, and switch the tab to
    /// developer mode for local addresses (or always, with `Config::dev`).
    async fn prepare_dev(&self, url: &str) {
        let want = self.cfg.dev || devlog::is_local(url);
        let sessions = {
            let mut st = self.shared.lock().unwrap();
            let Some(tab) = st.current_tab_mut() else { return };
            tab.log.clear();
            if !want || tab.dev {
                return;
            }
            tab.dev = true;
            let id = tab.target_id.clone();
            st.sessions.iter().filter(|(_, s)| s.tab == id).map(|(k, _)| k.clone()).collect::<Vec<_>>()
        };
        for session in sessions {
            if let Err(e) = events::enable_dev(&self.conn, &session).await {
                debug(&format!("developer mode: {e:#}"));
            }
        }
    }

    /// Console messages and uncaught errors on the current page, at `min`
    /// level or above. Written by the page: treat as untrusted.
    pub fn console_report(&self, min: Level) -> String {
        let st = self.shared.lock().unwrap();
        st.current_tab().map(|t| t.log.console_report(min, t.dev)).unwrap_or_default()
    }

    /// Requests on the current page that failed, and how many b4AI blocked.
    pub fn requests_report(&self) -> String {
        let st = self.shared.lock().unwrap();
        st.current_tab().map(|t| t.log.requests_report(t.blocked)).unwrap_or_default()
    }

    /// Which frame an element id belongs to.
    fn frame_for(&self, id: u32) -> Result<String> {
        let st = self.shared.lock().unwrap();
        let tab = st.current_tab().context("no open tab")?;
        if id < FRAME_ID_RANGE {
            return st.top_frame().context("tab has no frame yet");
        }
        let k = id / FRAME_ID_RANGE;
        st.frame_ranges
            .get(&k)
            .filter(|f| {
                st.frames
                    .get(*f)
                    .is_some_and(|f| f.tab == tab.target_id && f.ctx.is_some() && f.base == k * FRAME_ID_RANGE)
            })
            .cloned()
            .ok_or_else(|| anyhow!("element [{id}] is no longer on the page; take a new snapshot"))
    }

    /// From a frame up to the top: (session of the parent frame, frame id).
    fn frame_chain(&self, frame: &str) -> Vec<(String, String)> {
        let st = self.shared.lock().unwrap();
        let mut chain = vec![];
        let mut cur = frame.to_string();
        while let Some(f) = st.frames.get(&cur) {
            let Some(parent) = f.parent.clone() else { break };
            let Some(parent_session) = st.frames.get(&parent).map(|p| p.session.clone()) else { break };
            chain.push((parent_session, cur.clone()));
            cur = parent;
        }
        chain
    }

    async fn frame_owner(&self, parent: &str, frame_id: &str) -> Result<i64> {
        let r = self.conn.call(Some(parent), "DOM.getFrameOwner", json!({ "frameId": frame_id })).await?;
        r["backendNodeId"].as_i64().context("frame has no owner element")
    }

    /// Offset of a frame's viewport inside the tab's viewport.
    async fn frame_offset(&self, frame: &str) -> Result<(f64, f64)> {
        let (mut x, mut y) = (0.0, 0.0);
        for (parent, frame_id) in self.frame_chain(frame) {
            let node = self.frame_owner(&parent, &frame_id).await?;
            let r = self.conn.call(Some(&parent), "DOM.getBoxModel", json!({ "backendNodeId": node })).await?;
            let quad = r["model"]["content"].as_array().context("frame has no box")?;
            x += quad.first().and_then(Value::as_f64).unwrap_or(0.0);
            y += quad.get(1).and_then(Value::as_f64).unwrap_or(0.0);
        }
        Ok((x, y))
    }

    /// Scroll the frames containing `frame` into view, outermost first.
    async fn reveal_frame(&self, frame: &str) {
        for (parent, frame_id) in self.frame_chain(frame).into_iter().rev() {
            if let Ok(node) = self.frame_owner(&parent, &frame_id).await {
                let _ =
                    self.conn.call(Some(&parent), "DOM.scrollIntoViewIfNeeded", json!({ "backendNodeId": node })).await;
            }
        }
    }

    async fn click(&self, id: u32) -> Result<()> {
        let frame = self.frame_for(id)?;
        self.reveal_frame(&frame).await;
        let p = self.eval_in(&frame, &format!("__b4ai.point({id})")).await?;
        if let Some(cover) = p["covered"].as_str() {
            bail!("[{id}] is hidden behind another element (\"{cover}\"); close that popup or banner first");
        }
        let (ox, oy) = self.frame_offset(&frame).await?;
        let (x, y) = (p["x"].as_f64().unwrap_or(0.0) + ox, p["y"].as_f64().unwrap_or(0.0) + oy);
        let top = self.top().await?;
        for (kind, buttons) in [("mouseMoved", 0), ("mousePressed", 1), ("mouseReleased", 0)] {
            let mut ev = json!({ "type": kind, "x": x, "y": y, "buttons": buttons });
            if kind != "mouseMoved" {
                ev["button"] = json!("left");
                ev["clickCount"] = json!(1);
            }
            self.conn.call(Some(&top), "Input.dispatchMouseEvent", ev).await?;
        }
        Ok(())
    }

    /// Put files in the upload field behind element `id` (the input itself,
    /// or the button or label that stands for a hidden one).
    async fn upload(&self, frame: &str, id: u32, paths: &[String]) -> Result<()> {
        let (ctx, _) = self.world(frame).await?;
        let session = self.session_of(frame)?;
        let r = self
            .conn
            .call(
                Some(&session),
                "Runtime.evaluate",
                json!({ "expression": format!("__b4ai.fileInput({id})"), "contextId": ctx }),
            )
            .await?;
        if let Some(ex) = r.get("exceptionDetails") {
            bail!("{}", exception_message(ex));
        }
        let object = r["result"]["objectId"].as_str().context("no file field found")?.to_string();
        let set = self
            .conn
            .call(Some(&session), "DOM.setFileInputFiles", json!({ "files": paths, "objectId": object }))
            .await;
        let _ = self.conn.call(Some(&session), "Runtime.releaseObject", json!({ "objectId": object })).await;
        set.map(|_| ()).context("could not choose the files")
    }

    /// Tables, repeated items and structured data of the current page.
    async fn extract(&self, top: &str, max_chars: usize) -> Result<Snapshot> {
        self.apply_hiding(top).await;
        let v = self.eval_in(top, &format!("__b4ai.extract({max_chars})")).await?;
        let notices = std::mem::take(&mut self.shared.lock().unwrap().notices);
        Ok(Snapshot {
            url: v["url"].as_str().unwrap_or_default().into(),
            title: v["title"].as_str().unwrap_or_default().into(),
            body: v["body"].as_str().unwrap_or_default().into(),
            truncated: v["truncated"].as_bool().unwrap_or(false),
            summary: v["summary"].as_str().map(String::from),
            tabs: self.tab_list().await,
            notices,
            ..Default::default()
        })
    }

    async fn press_key(&self, key: &str) -> Result<()> {
        let k = keys::lookup(key).ok_or_else(|| anyhow!("unknown key '{key}'"))?;
        let mut down = json!({
            "type": if k.text.is_empty() { "rawKeyDown" } else { "keyDown" },
            "key": k.key, "code": k.code,
            "windowsVirtualKeyCode": k.key_code, "nativeVirtualKeyCode": k.key_code,
        });
        if !k.text.is_empty() {
            down["text"] = json!(k.text);
            down["unmodifiedText"] = json!(k.text);
        }
        self.cdp("Input.dispatchKeyEvent", down).await?;
        self.cdp(
            "Input.dispatchKeyEvent",
            json!({ "type": "keyUp", "key": k.key, "code": k.code,
                    "windowsVirtualKeyCode": k.key_code, "nativeVirtualKeyCode": k.key_code }),
        )
        .await?;
        Ok(())
    }

    async fn history(&self, delta: i64) -> Result<()> {
        let h = self.cdp("Page.getNavigationHistory", json!({})).await?;
        let index = h["currentIndex"].as_i64().unwrap_or(0) + delta;
        let entry = h["entries"]
            .as_array()
            .and_then(|e| usize::try_from(index).ok().and_then(|i| e.get(i)))
            .ok_or_else(|| anyhow!("no {} page in history", if delta < 0 { "previous" } else { "next" }))?;
        self.cdp("Page.navigateToHistoryEntry", json!({ "entryId": entry["id"] })).await?;
        Ok(())
    }

    /// Switch to tabs the page opened (popups, `window.open`).
    async fn adopt_popups(&self) -> Result<()> {
        let popups = std::mem::take(&mut self.shared.lock().unwrap().popups);
        for target in popups {
            self.attach_tab(&target).await?;
            self.wait_ready(Duration::from_secs(10)).await;
            let url =
                self.eval("location.href").await.ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default();
            if let Some(Err(reason)) = self.cfg.domains.as_ref().map(|d| d.check(&url)) {
                self.conn.call(None, "Target.closeTarget", json!({ "targetId": target })).await?;
                for _ in 0..20 {
                    if !self.shared.lock().unwrap().tabs.iter().any(|t| t.target_id == target) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                let mut st = self.shared.lock().unwrap();
                st.notices.retain(|n| n != "a tab was closed");
                st.notices.push(format!("the page tried to open a new tab, which was closed: {reason}"));
                continue;
            }
            let n = self.shared.lock().unwrap().tabs.len();
            self.shared.lock().unwrap().notices.push(format!("the page opened a new tab; now on tab {n}"));
        }
        Ok(())
    }

    /// A page load stopped by the site rules leaves Chrome's error page;
    /// go back to where the agent was.
    async fn leave_blocked_page(&self) {
        let blocked = self.shared.lock().unwrap().notices.iter().any(|n| n.starts_with("blocked a page load"));
        if !blocked {
            return;
        }
        let on_error = self.eval("location.href").await.ok().and_then(|v| v.as_str().map(String::from));
        if on_error.is_some_and(|u| u.starts_with("chrome-error:")) && self.history(-1).await.is_ok() {
            self.wait_ready(Duration::from_secs(10)).await;
        }
    }

    /// Reject cookie banners in the page and its frames.
    async fn handle_consent(&self) {
        for _round in 0..2 {
            let mut acted = false;
            for frame in self.tab_frames() {
                if let Ok(Value::String(note)) = self.eval_in(&frame, "__b4ai.consent()").await {
                    self.shared.lock().unwrap().notices.push(note);
                    acted = true;
                }
            }
            if !acted {
                break;
            }
            self.wait_ready(Duration::from_secs(3)).await;
        }
    }

    /// Hide ads and annoyances using the filter lists' element rules.
    /// Returns how many elements are hidden.
    async fn apply_hiding(&self, frame: &str) -> usize {
        let Some(blocker) = &self.blocker else { return 0 };
        let found = match self.eval_in(frame, "__b4ai.newClassIds()").await {
            Ok(v) => v,
            Err(e) => {
                debug(&format!("hiding skipped: {e:#}"));
                return 0;
            }
        };
        let url = self.shared.lock().unwrap().frames.get(frame).map(|f| f.url.clone()).unwrap_or_default();
        let rules = blocker.page_rules(&url);
        let strings = |v: &Value| -> Vec<String> {
            v.as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default()
        };
        let mut selectors = if found["first"] == true { rules.hide } else { vec![] };
        if !rules.generic_hide {
            selectors.extend(blocker.generic_rules(
                &strings(&found["classes"]),
                &strings(&found["ids"]),
                &rules.exceptions,
            ));
        }
        debug(&format!("{} hiding rules for {url}", selectors.len()));
        if selectors.is_empty() {
            return 0;
        }
        self.eval_in(frame, &format!("__b4ai.applyHide({})", json!(selectors)))
            .await
            .ok()
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize
    }

    /// Tell our world in `frame` which iframe element shows each child frame.
    async fn tag_frames(&self, frame: &str, ctx: i64) {
        let (session, children): (String, Vec<String>) = {
            let st = self.shared.lock().unwrap();
            let Some(f) = st.frames.get(frame) else { return };
            let children =
                st.frames.iter().filter(|(_, c)| c.parent.as_deref() == Some(frame)).map(|(k, _)| k.clone()).collect();
            (f.session.clone(), children)
        };
        let session = session.as_str();
        for child in children {
            let frame_id = child.clone();
            let tag = async {
                let node = self.frame_owner(session, &frame_id).await?;
                let r = self
                    .conn
                    .call(Some(session), "DOM.resolveNode", json!({ "backendNodeId": node, "executionContextId": ctx }))
                    .await?;
                let object = r["object"]["objectId"].as_str().context("no object")?.to_string();
                self.conn
                    .call(
                        Some(session),
                        "Runtime.callFunctionOn",
                        json!({ "objectId": object, "functionDeclaration": "function (k) { this.__b4aiFrame = k; }",
                                "arguments": [{ "value": child }] }),
                    )
                    .await?;
                let _ = self.conn.call(Some(session), "Runtime.releaseObject", json!({ "objectId": object })).await;
                Ok::<_, anyhow::Error>(())
            };
            if let Err(e) = tag.await {
                debug(&format!("could not link frame {frame_id}: {e:#}"));
            }
        }
    }

    /// Snapshot one frame, splicing in the snapshots of its cross-site frames.
    fn snapshot_frame<'a>(
        &'a self,
        frame: &'a str,
        mode: Mode,
        budget: usize,
        depth: usize,
    ) -> BoxFuture<'a, Result<Part>> {
        Box::pin(async move {
            let (ctx, _) = self.world(frame).await?;
            self.tag_frames(frame, ctx).await;
            let v = self.eval_in(frame, &format!("__b4ai.snapshot('{}', {budget})", mode.as_str())).await?;
            let mut part: Part = serde_json::from_value(v).context("reading snapshot")?;
            if !part.body.contains('\u{1}') {
                return Ok(part);
            }
            let mut body = String::new();
            for line in part.body.lines() {
                let Some(child) = line.strip_prefix('\u{1}') else {
                    body.push_str(line);
                    body.push('\n');
                    continue;
                };
                if depth >= MAX_FRAME_DEPTH {
                    continue;
                }
                let left = budget.saturating_sub(body.len());
                let sub = self.snapshot_frame(child, mode, left, depth + 1).await;
                if let Err(e) = &sub {
                    debug(&format!("frame snapshot failed: {e:#}"));
                }
                if let Ok(sub) = sub {
                    if !sub.body.trim().is_empty() {
                        body.push_str(sub.body.trim_end());
                        body.push('\n');
                    }
                    part.elements += sub.elements;
                    part.hidden_removed += sub.hidden_removed;
                    part.truncated |= sub.truncated;
                }
            }
            part.body = body;
            Ok(part)
        })
    }

    async fn tab_list(&self) -> Vec<String> {
        let (tabs, current): (Vec<String>, usize) = {
            let st = self.shared.lock().unwrap();
            (st.tabs.iter().map(|t| t.target_id.clone()).collect(), st.current)
        };
        if tabs.len() < 2 {
            return vec![];
        }
        let infos = self.conn.call(None, "Target.getTargets", json!({})).await.unwrap_or_default();
        let title_of = |id: &str| -> String {
            infos["targetInfos"]
                .as_array()
                .and_then(|a| a.iter().find(|t| t["targetId"] == id))
                .and_then(|t| t["title"].as_str().filter(|s| !s.is_empty()).or_else(|| t["url"].as_str()))
                .unwrap_or("")
                .chars()
                .take(40)
                .collect()
        };
        tabs.iter()
            .enumerate()
            .map(|(i, id)| format!("[{}{}] {}", i + 1, if i == current { "*" } else { "" }, title_of(id)))
            .collect()
    }
}

impl Backend for ChromiumBackend {
    async fn batch_context(&mut self, action: Option<&Action>) -> Result<String> {
        self.before_action().await?;
        let sid = self.top().await?;
        if let Some(Action::Type { id, .. } | Action::Click { id } | Action::Select { id, .. }) = action {
            let frame = self.frame_for(*id)?;
            if self.eval_in(&frame, &format!("__b4ai.batchTarget({id})")).await? != true {
                bail!("target changed, disappeared or is disabled. Take a fresh snapshot");
            }
        }
        let tree = self.conn.call(Some(&sid), "Page.getFrameTree", json!({})).await?;
        let root = &tree["frameTree"]["frame"];
        let loader = root["loaderId"].as_str().context("missing document identity")?;
        let url = self.eval("location.href").await?;
        self.ensure_current()?;
        Ok(json!([sid, loader, url]).to_string())
    }

    async fn perform(&mut self, action: &Action) -> Result<()> {
        self.before_action().await?;
        let settle = |secs| Duration::from_secs(secs);
        match action {
            Action::Navigate { url } => {
                let url = normalize_url(url);
                self.prepare_dev(&url).await;
                let r = self.cdp("Page.navigate", json!({ "url": url })).await?;
                if let Some(err) = r["errorText"].as_str().filter(|e| !e.is_empty()) {
                    bail!("could not open {url}: {err}");
                }
                self.wait_ready(settle(15)).await;
            }
            Action::Click { id } => {
                self.click(*id).await?;
                self.wait_ready(settle(10)).await;
            }
            Action::Type { id, text, submit } => {
                let frame = self.frame_for(*id)?;
                if self.frame_chain(&frame).is_empty() {
                    let focused = self.eval_in(&frame, &format!("__b4ai.focus({id})")).await?;
                    anyhow::ensure!(
                        focused == Value::Bool(true),
                        "could not put the cursor in [{id}]; it may not be a text field"
                    );
                } else {
                    // Keyboard input only reaches a cross-site frame after a real click.
                    self.click(*id).await?;
                    self.eval_in(&frame, &format!("__b4ai.focus({id})")).await?;
                }
                if text.is_empty() {
                    self.press_key("Delete").await?;
                } else {
                    self.cdp("Input.insertText", json!({ "text": text })).await?;
                }
                if *submit {
                    self.press_key("Enter").await?;
                }
                self.wait_ready(settle(if *submit { 10 } else { 3 })).await;
            }
            Action::Select { id, value } => {
                let frame = self.frame_for(*id)?;
                self.eval_in(&frame, &format!("__b4ai.select({id}, {})", json!(value))).await?;
                self.wait_ready(settle(5)).await;
            }
            Action::Upload { id, paths } => {
                let frame = self.frame_for(*id)?;
                self.upload(&frame, *id, paths).await?;
                self.wait_ready(settle(10)).await;
            }
            Action::Press { key } => {
                self.press_key(key).await?;
                self.wait_ready(settle(10)).await;
            }
            Action::Scroll { dir } => {
                let d = match dir {
                    ScrollDir::Up => "up",
                    ScrollDir::Down => "down",
                    ScrollDir::Top => "top",
                    ScrollDir::Bottom => "bottom",
                };
                self.eval(&format!("__b4ai.scroll('{d}')")).await?;
                self.wait_ready(settle(4)).await;
            }
            Action::Back => {
                self.history(-1).await?;
                self.wait_ready(settle(10)).await;
            }
            Action::Forward => {
                self.history(1).await?;
                self.wait_ready(settle(10)).await;
            }
            Action::Reload => {
                if let Some(t) = self.shared.lock().unwrap().current_tab_mut() {
                    t.log.clear();
                }
                self.cdp("Page.reload", json!({})).await?;
                self.wait_ready(settle(15)).await;
            }
            Action::SwitchTab { index } => {
                let mut st = self.shared.lock().unwrap();
                anyhow::ensure!(*index >= 1 && *index <= st.tabs.len(), "there is no tab {index}");
                st.current = index - 1;
            }
            Action::CloseTab { index } => {
                let target = {
                    let st = self.shared.lock().unwrap();
                    let i = index.map(|i| i.wrapping_sub(1)).unwrap_or(st.current);
                    st.tabs.get(i).map(|t| t.target_id.clone()).ok_or_else(|| anyhow!("there is no such tab"))?
                };
                self.conn.call(None, "Target.closeTarget", json!({ "targetId": target })).await?;
                // Wait for the browser to confirm, so the tab list is right.
                for _ in 0..20 {
                    if !self.shared.lock().unwrap().tabs.iter().any(|t| t.target_id == target) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                self.shared.lock().unwrap().notices.retain(|n| n != "a tab was closed");
            }
        }
        self.ensure_current()?;
        self.adopt_popups().await?;
        self.leave_blocked_page().await;
        self.ensure_current()?;
        self.settle_payment().await?;
        self.ensure_current()?;
        Ok(())
    }

    async fn locate(&mut self, on: &b4ai_core::script::Locator) -> Result<Option<u32>> {
        self.before_action().await?;
        let expr = format!("__b4ai.locate({}, {}, {})", json!(on.role), json!(on.name), on.nth);
        let frames = self.tab_frames();
        // The top frame is first.
        let frames = if on.framed { frames.get(1..).unwrap_or_default() } else { frames.get(..1).unwrap_or_default() };
        for frame in frames {
            match self.eval_in(frame, &expr).await {
                Ok(v) => {
                    if let Some(id) = v.as_u64() {
                        return Ok(u32::try_from(id).ok());
                    }
                }
                Err(e) if on.framed => debug(&format!("looking in a frame: {e:#}")),
                Err(e) => return Err(e),
            }
        }
        Ok(None)
    }

    async fn login_form(&mut self) -> Result<Option<LoginForm>> {
        self.before_action().await?;
        // The top frame first, then embedded sign-in frames.
        for frame in self.tab_frames() {
            match self.eval_in(&frame, "__b4ai.loginForm()").await {
                Ok(Value::Null) => continue,
                Ok(v) => return Ok(Some(serde_json::from_value(v).context("reading the sign-in fields")?)),
                Err(e) => debug(&format!("looking for sign-in fields: {e:#}")),
            }
        }
        Ok(None)
    }

    async fn inspect(&mut self, action: &Action) -> Result<ActionFacts> {
        self.before_action().await?;
        let page_url = self.eval("location.href").await?.as_str().unwrap_or_default().to_string();
        let (frame, expr) = match action {
            Action::Click { id } | Action::Type { id, .. } | Action::Select { id, .. } | Action::Upload { id, .. } => {
                (self.frame_for(*id)?, format!("__b4ai.facts({id})"))
            }
            Action::Press { .. } => (self.top_frame().await?, "__b4ai.facts(null)".to_string()),
            _ => return Ok(ActionFacts { page_url, ..Default::default() }),
        };
        let v = self.eval_in(&frame, &expr).await?;
        if v.is_null() {
            return Ok(ActionFacts { page_url, ..Default::default() });
        }
        Ok(ActionFacts {
            page_url,
            destination: v["destination"].as_str().map(String::from),
            target: Some(serde_json::from_value(v).context("reading element facts")?),
        })
    }

    async fn snapshot(&mut self, mode: Mode, max_chars: usize) -> Result<Snapshot> {
        self.recover().await?;
        if self.recovery.is_some() && mode != Mode::Full {
            bail!("browser state changed. Take a full snapshot before continuing");
        }
        if self.cfg.reject_cookies && self.recovery.is_none() {
            self.handle_consent().await;
        }
        let top = self.top_frame().await?;
        let mut selected = None;
        let mode = if mode == Mode::Auto {
            let choice = self.eval_in(&top, "__b4ai.chooseMode()").await?;
            let choice = choice.as_str().unwrap_or("full");
            if choice == "visual" {
                selected = Some("auto: visual page. Request a screenshot for visual details.".to_owned());
                Mode::Full
            } else {
                selected = Some(format!("auto: {choice}"));
                choice.parse()?
            }
        } else {
            mode
        };
        if mode == Mode::Extract {
            let mut snap = self.extract(&top, max_chars).await?;
            if let Some(note) = selected {
                snap.notices.push(note);
            }
            return Ok(snap);
        }
        let hidden = self.apply_hiding(&top).await;
        let part = self.snapshot_frame(&top, mode, max_chars, 0).await?;
        let (mut notices, blocked) = {
            let mut st = self.shared.lock().unwrap();
            let blocked = st.current_tab().map_or(0, |t| t.blocked);
            let mut notices = std::mem::take(&mut st.notices);
            if let Some(problems) = st.current_tab_mut().filter(|t| t.dev).and_then(|t| t.log.take_new_problems()) {
                notices.push(problems);
            }
            (notices, blocked)
        };
        notices.extend(part.notices);
        notices.extend(selected);
        let tabs = self.tab_list().await;
        self.ensure_current()?;
        let reset = self.recovery.is_some();
        if let Some(reason) = self.recovery.take() {
            notices.insert(0, reason.to_owned());
        }
        Ok(Snapshot {
            url: part.url,
            title: part.title,
            body: part.body,
            elements: part.elements,
            hidden_removed: part.hidden_removed,
            truncated: part.truncated,
            tabs,
            reset,
            notices,
            blocked: blocked + hidden,
            summary: None,
        })
    }

    async fn screenshot(&mut self, opts: &ShotOptions) -> Result<Screenshots> {
        self.before_action().await?;
        if let Some(s) = opts.screen {
            self.cdp(
                "Emulation.setDeviceMetricsOverride",
                json!({ "width": s.width, "height": s.height, "deviceScaleFactor": 1, "mobile": s.mobile }),
            )
            .await?;
        }
        let result = self.capture(opts).await;
        if opts.screen.is_some() {
            // Back to the normal size even when the capture failed.
            let _ = self.cdp("Emulation.clearDeviceMetricsOverride", json!({})).await;
        }
        result
    }
}

/// Resolves once the page has drawn twice and lazy content had a moment to load.
const SETTLE: &str = "new Promise(r => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(r, 150))))";

impl ChromiumBackend {
    /// One JPEG of what is on screen now.
    async fn shot(&self) -> Result<Vec<u8>> {
        let r = self.cdp("Page.captureScreenshot", json!({ "format": "jpeg", "quality": 70 })).await?;
        let data = r["data"].as_str().context("no screenshot data")?;
        Ok(base64::engine::general_purpose::STANDARD.decode(data)?)
    }

    /// The pictures for `screenshot`, at whatever size the page has now. A full
    /// page is scrolled through one screen at a time (so lazy images load and
    /// each picture stays readable), then put back where it was.
    async fn capture(&self, opts: &ShotOptions) -> Result<Screenshots> {
        self.eval(SETTLE).await?;
        let m = self
            .eval(
                // What is on screen (the visual viewport), which on a page wider than a phone
                // is smaller than the layout (innerWidth x innerHeight).
                "(() => { const e = document.scrollingElement || document.documentElement; \
                 const v = window.visualViewport; \
                 return [v ? v.width : innerWidth, v ? v.height : innerHeight, e.scrollHeight, scrollX, scrollY, \
                 e.scrollWidth, innerWidth]; })()",
            )
            .await?;
        let num = |i: usize| m[i].as_f64().unwrap_or(0.0).max(0.0);
        let (width, height, page, x, y) = (num(0) as u32, num(1).max(1.0) as u32, num(2) as u32, num(3), num(4));
        let mut size = opts.screen.map(|s| s.label()).unwrap_or_else(|| format!("{width}x{height}"));
        let (page_width, layout_width) = (num(5) as u32, num(6) as u32);
        if page_width.max(layout_width) > width + 1 {
            size.push_str(&format!(
                " (note: the page is {} px wide, wider than the screen, so part of it is off to the side)",
                page_width.max(layout_width)
            ));
        }
        if !opts.full_page {
            return Ok(Screenshots {
                images: vec![self.shot().await?],
                note: format!("{size}: the visible part of the page"),
            });
        }
        let total = page.div_ceil(height).max(1);
        let count = total.min(opts.screens());
        let mut images = Vec::with_capacity(count as usize);
        for i in 0..count {
            self.eval(&format!("(window.scrollTo(0, {}), {SETTLE})", i * height)).await?;
            images.push(self.shot().await?);
        }
        let _ = self.eval(&format!("window.scrollTo({x}, {y})")).await;
        let note = if count == total {
            format!("{size}: the whole page in {count} screen(s), top to bottom")
        } else {
            format!(
                "{size}: screens 1-{count} of {total}, top to bottom (the page is {page} px tall). \
                 Ask for more screens, or scroll and take another screenshot, to see the rest."
            )
        };
        Ok(Screenshots { images, note })
    }
}

/// Print internal details when B4AI_DEBUG is set.
pub(crate) fn debug(msg: &str) {
    if std::env::var_os("B4AI_DEBUG").is_some() {
        eprintln!("b4ai debug: {msg}");
    }
}

async fn load_blocker(cfg: &Config) -> Option<Arc<Blocker>> {
    if !cfg.block_ads {
        return None;
    }
    match Blocker::load().await {
        Ok(b) => Some(Arc::new(b)),
        Err(e) => {
            eprintln!("b4ai: ad blocking is off: {e:#}");
            None
        }
    }
}

fn is_navigation_error(e: &anyhow::Error) -> bool {
    let s = format!("{e:#}");
    s.contains("context")
        || s.contains("No frame")
        || s.contains("Inspected target navigated")
        || s.contains("frame is gone")
}

fn exception_message(ex: &Value) -> String {
    let raw = ex["exception"]["description"].as_str().or_else(|| ex["text"].as_str()).unwrap_or("script error");
    let first = raw.lines().next().unwrap_or(raw);
    first.strip_prefix("Error: ").unwrap_or(first).to_string()
}
