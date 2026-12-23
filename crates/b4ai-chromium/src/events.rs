//! Browser state shared between the backend and the event loop: tabs,
//! frames, network activity and request blocking.
//!
//! Frames are tracked by frame id. A cross-site frame may live in its
//! parent's session or in a session of its own (site isolation); the rest of
//! the code does not need to care which.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{Context, Result};
use b4ai_blocklist::Blocker;
use b4ai_cdp::{Connection, Event};
use b4ai_core::{PaymentRequired, RequestSigner, WalletProvider};
use b4ai_guard::DomainRules;
use serde_json::{Value, json};

use crate::devlog::{self, DevLog};
use tokio::sync::broadcast::error::RecvError;
use tokio::task::JoinSet;

/// Elements in embedded frames get ids from their own range, so an id alone
/// tells us which frame it belongs to: frame k uses k*FRAME_ID_RANGE + 1...
pub const FRAME_ID_RANGE: u32 = 100_000;

#[derive(Default)]
pub struct Shared {
    /// Incremented on lost events. Only a completed reconciliation acknowledges it.
    pub revision: u64,
    pub crashed: Vec<String>,
    pub tabs: Vec<Tab>,
    pub current: usize,
    pub sessions: HashMap<String, SessInfo>,
    pub frames: HashMap<String, Frame>,
    /// Frame id-range number -> frame id that owns it.
    pub frame_ranges: HashMap<u32, String>,
    pub next_range: u32,
    /// Tabs opened by the page (popups) that we have not switched to yet.
    pub popups: Vec<String>,
    /// Messages for the agent, shown with the next result.
    pub notices: Vec<String>,
    /// Wallet requests from pages still being handled (a person may be
    /// deciding); the page isn't "ready" until they are answered.
    pub wallet_busy: usize,
    /// When a wallet request last started or finished; apps often make
    /// several in a row, so the page isn't ready until they've paused.
    pub wallet_last: Option<Instant>,
    /// A page that answered 402 Payment Required, waiting to be paid.
    pub payment_required: Option<PaymentRequired>,
    /// Payment headers to add when these URLs are loaded next.
    pub pay_headers: HashMap<String, (String, String)>,
    /// URLs loaded with a payment, whose settlement we want to report.
    pub paid: HashMap<String, String>,
}

/// What the event loop needs besides the browser state.
pub struct Hooks {
    pub blocker: Option<Arc<Blocker>>,
    pub domains: Option<Arc<DomainRules>>,
    pub wallet: Option<WalletHook>,
    /// Signs every request with the agent's identity (Web Bot Auth).
    pub signer: Option<Arc<dyn RequestSigner>>,
    /// Look after every tab, whoever opens it (see `served.rs`).
    pub every_tab: bool,
}

pub struct WalletHook {
    pub provider: Arc<dyn WalletProvider>,
    /// Name of the hidden function pages call to reach the wallet.
    pub binding: String,
    /// Name of the function we call back with answers.
    pub resolve: String,
}

impl Hooks {
    /// Requests have to pass through us.
    pub fn intercepts(&self) -> bool {
        self.blocker.is_some() || self.domains.is_some() || self.wallet.is_some() || self.signer.is_some()
    }
}

pub struct Tab {
    pub target_id: String,
    pub session: String,
    /// Requests blocked since the tab's last navigation.
    pub blocked: usize,
    /// Developer mode: console messages are collected (see `devlog`).
    pub dev: bool,
    /// Console messages and failed requests since the agent opened the page.
    pub log: DevLog,
}

impl Tab {
    pub fn new(target_id: &str, session: &str, dev: bool) -> Self {
        Self { target_id: target_id.into(), session: session.into(), blocked: 0, dev, log: DevLog::default() }
    }
}

pub struct SessInfo {
    /// Target id of the tab this session belongs to.
    pub tab: String,
    pub root_frame: String,
    pub inflight: HashMap<String, Instant>,
    pub last_network: Option<Instant>,
    /// Method, URL and resource type of requests still loading, to report
    /// the ones that fail.
    pub requests: HashMap<String, (String, String, String)>,
}

pub struct Frame {
    pub session: String,
    pub parent: Option<String>,
    pub tab: String,
    /// Our isolated world in the frame's current document, and its id base.
    pub ctx: Option<i64>,
    pub base: u32,
    pub url: String,
}

impl Frame {
    fn new(session: &str, parent: Option<String>, tab: &str) -> Self {
        Self { session: session.into(), parent, tab: tab.into(), ctx: None, base: 0, url: String::new() }
    }
}

impl SessInfo {
    pub fn new(tab: &str) -> Self {
        Self {
            tab: tab.into(),
            root_frame: String::new(),
            inflight: HashMap::new(),
            last_network: None,
            requests: HashMap::new(),
        }
    }
}

impl Shared {
    pub fn current_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.current)
    }

    pub fn current_tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.current)
    }

    /// Top frame id of the current tab.
    pub fn top_frame(&self) -> Option<String> {
        let tab = self.current_tab()?;
        self.sessions.get(&tab.session).map(|s| s.root_frame.clone()).filter(|f| !f.is_empty())
    }

    fn tab_mut(&mut self, target_id: &str) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.target_id == target_id)
    }

    /// URL of the top document of the tab a session belongs to.
    fn top_url(&self, session: &str) -> String {
        let Some(s) = self.sessions.get(session) else { return String::new() };
        self.tabs
            .iter()
            .find(|t| t.target_id == s.tab)
            .and_then(|t| self.sessions.get(&t.session))
            .and_then(|top| self.frames.get(&top.root_frame))
            .map(|f| f.url.clone())
            .unwrap_or_default()
    }

    fn tab_of(&self, session: &str) -> Option<String> {
        self.sessions.get(session).map(|s| s.tab.clone())
    }

    /// The tab a session belongs to.
    fn tab_for_session(&mut self, session: &str) -> Option<&mut Tab> {
        let tab = self.tab_of(session)?;
        self.tab_mut(&tab)
    }

    pub fn remove_tab(&mut self, target_id: &str) {
        let Some(pos) = self.tabs.iter().position(|t| t.target_id == target_id) else { return };
        self.tabs.remove(pos);
        self.sessions.retain(|_, s| s.tab != target_id);
        self.frames.retain(|_, f| f.tab != target_id);
        if self.current > pos || self.current >= self.tabs.len() {
            self.current = self.current.saturating_sub(1);
        }
    }

    /// Record every frame of a frame tree (from `Page.getFrameTree`).
    pub fn register_tree(&mut self, session: &str, tab: &str, node: &Value) {
        let frame = &node["frame"];
        let Some(id) = frame["id"].as_str() else { return };
        let parent = frame["parentId"].as_str().map(String::from);
        let f = self.frames.entry(id.to_string()).or_insert_with(|| Frame::new(session, parent.clone(), tab));
        f.session = session.to_string();
        f.parent = parent;
        f.url = frame["url"].as_str().unwrap_or_default().to_string();
        for child in node["childFrames"].as_array().into_iter().flatten() {
            self.register_tree(session, tab, child);
        }
    }
}

/// Start reporting console messages and the browser's own warnings on a
/// session. Only for dev tabs: anti-bot scripts can notice `Runtime.enable`.
pub async fn enable_dev(conn: &Connection, session: &str) -> Result<()> {
    conn.call(Some(session), "Runtime.enable", json!({})).await?;
    conn.call(Some(session), "Log.enable", json!({})).await?;
    Ok(())
}

/// Enable what we need on a new session (a tab or a cross-site frame).
/// Frames start paused, so blocking is in place before they load anything;
/// we resume them at the end whatever happens.
pub async fn init_session(conn: &Connection, shared: &Arc<Mutex<Shared>>, session: &str, hooks: &Hooks) -> Result<()> {
    let result = async {
        let s = Some(session);
        conn.call(s, "Page.enable", json!({})).await?;
        let _ = conn.call(s, "Inspector.enable", json!({})).await;
        let tree = conn.call(s, "Page.getFrameTree", json!({})).await?;
        {
            let mut st = shared.lock().unwrap();
            let tab = st.tab_of(session).context("session is gone")?;
            let root = tree["frameTree"]["frame"]["id"].as_str().context("session has no frame")?.to_string();
            st.register_tree(session, &tab, &tree["frameTree"]);
            if let Some(info) = st.sessions.get_mut(session) {
                info.root_frame = root;
            }
        }
        conn.call(s, "Network.enable", json!({})).await?;
        let dev = shared.lock().unwrap().tab_for_session(session).is_some_and(|t| t.dev);
        if dev {
            enable_dev(conn, session).await?;
        }
        if hooks.intercepts() {
            let mut patterns = vec![json!({ "urlPattern": "*", "requestStage": "Request" })];
            if hooks.wallet.is_some() {
                // To see pages that answer 402 Payment Required.
                patterns.push(json!({ "urlPattern": "*", "resourceType": "Document", "requestStage": "Response" }));
            }
            conn.call(s, "Fetch.enable", json!({ "patterns": patterns })).await?;
        }
        conn.call(
            s,
            "Target.setAutoAttach",
            json!({ "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true,
                    "filter": [{ "type": "iframe" }] }),
        )
        .await?;
        Ok(())
    }
    .await;
    let _ = conn.call(Some(session), "Runtime.runIfWaitingForDebugger", json!({})).await;
    result
}

const MAX_HANDLERS: usize = 128;

pub struct EventLoop {
    task: tokio::task::JoinHandle<()>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
}
impl EventLoop {
    pub async fn shutdown(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
            let _ = (&mut self.task).await;
        }
    }
}
impl Drop for EventLoop {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub fn spawn(conn: Connection, shared: Arc<Mutex<Shared>>, hooks: Arc<Hooks>) -> EventLoop {
    let rx = conn.subscribe();
    spawn_with_receiver(conn, shared, hooks, rx)
}

pub(super) fn spawn_with_receiver(
    conn: Connection,
    shared: Arc<Mutex<Shared>>,
    hooks: Arc<Hooks>,
    mut rx: tokio::sync::broadcast::Receiver<Event>,
) -> EventLoop {
    let (stop, mut stopped) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let mut jobs = JoinSet::new();
        loop {
            tokio::select! {
                biased;
                _ = &mut stopped => break,
                _ = conn.closed() => break,
                result = jobs.join_next(), if !jobs.is_empty() => {
                    if matches!(result, Some(Err(_))) {
                        shared.lock().unwrap().revision += 1;
                    }
                }
                event = rx.recv(), if jobs.len() < MAX_HANDLERS => match event {
                    Ok(ev) => handle(&mut jobs, &conn, &shared, &hooks, ev),
                    Err(RecvError::Lagged(_)) => shared.lock().unwrap().revision += 1,
                    Err(RecvError::Closed) => break,
                }
            }
        }
        jobs.shutdown().await;
    });
    EventLoop { task, stop: Some(stop) }
}

fn handle(jobs: &mut JoinSet<()>, conn: &Connection, shared: &Arc<Mutex<Shared>>, hooks: &Arc<Hooks>, ev: Event) {
    let (blocker, domains) = (&hooks.blocker, &hooks.domains);
    let p = &ev.params;
    let str_of = |v: &Value| v.as_str().unwrap_or_default().to_string();
    match ev.method.as_str() {
        "Fetch.requestPaused" if !p["responseStatusCode"].is_null() => {
            let Some(sid) = ev.session_id else { return };
            response_paused(jobs, conn, shared, hooks, sid, p);
        }
        "Runtime.bindingCalled" => {
            let (Some(sid), Some(w)) = (ev.session_id, &hooks.wallet) else { return };
            if p["name"] != w.binding.as_str() {
                return;
            }
            wallet_call(jobs, conn, shared, w, sid, p);
        }
        "Fetch.requestPaused" => {
            let Some(sid) = ev.session_id else { return };
            let request_id = str_of(&p["requestId"]);
            let url = p["request"]["url"].as_str().unwrap_or_default();
            let kind = p["resourceType"].as_str().unwrap_or_default();
            let mut add_header = None;
            let block = {
                let mut st = shared.lock().unwrap();
                let frame_id = p["frameId"].as_str().unwrap_or_default();
                let main_doc = kind == "Document" && st.frames.get(frame_id).is_some_and(|f| f.parent.is_none());
                let source = st.top_url(&sid);
                // Site rules apply to every page load in a tab, however it started.
                let mut off_limits = if main_doc { domains.as_ref().and_then(|d| d.check(url).err()) } else { None };
                if main_doc
                    && off_limits.is_none()
                    && let (Some(w), Some(host)) = (&hooks.wallet, b4ai_guard::host_of(url))
                {
                    off_limits = w.provider.blocked_site(&host);
                }
                if main_doc && let Some(h) = st.pay_headers.remove(url) {
                    st.paid.insert(url.to_string(), h.0.clone());
                    add_header = Some(h);
                }
                if let Some(reason) = &off_limits {
                    st.notices.push(format!("blocked a page load: {reason}"));
                }
                let ad = off_limits.is_none()
                    && blocker.as_ref().is_some_and(|b| b.should_block(url, &source, kind, main_doc));
                if ad
                    && let Some(tab) = st.tab_of(&sid)
                    && let Some(t) = st.tab_mut(&tab)
                {
                    t.blocked += 1;
                }
                ad || off_limits.is_some()
            };
            let mut cont = json!({ "requestId": request_id });
            // The payment, when repeating a page request that asked for one,
            // and the agent's signature.
            let mut extra: Vec<(String, String)> = add_header.into_iter().collect();
            if !block && let Some(signer) = &hooks.signer {
                extra.extend(signer.sign(url));
            }
            if !extra.is_empty() {
                let mut headers: Vec<Value> = p["request"]["headers"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter(|(k, _)| !extra.iter().any(|(name, _)| name.eq_ignore_ascii_case(k)))
                    .map(|(k, v)| json!({ "name": k, "value": v.as_str().unwrap_or_default() }))
                    .collect();
                headers.extend(extra.into_iter().map(|(name, value)| json!({ "name": name, "value": value })));
                cont["headers"] = json!(headers);
            }
            let conn = conn.clone();
            jobs.spawn(async move {
                let s = Some(sid.as_str());
                let _ = if block {
                    conn.call(
                        s,
                        "Fetch.failRequest",
                        json!({ "requestId": request_id, "errorReason": "BlockedByClient" }),
                    )
                    .await
                } else {
                    conn.call(s, "Fetch.continueRequest", cont).await
                };
            });
        }
        "Target.attachedToTarget" => {
            if ev.session_id.is_none() && hooks.every_tab && p["targetInfo"]["type"] == "page" {
                let (target, sid) = (str_of(&p["targetInfo"]["targetId"]), str_of(&p["sessionId"]));
                {
                    let mut st = shared.lock().unwrap();
                    st.sessions.insert(sid.clone(), SessInfo::new(&target));
                    st.tabs.push(Tab::new(&target, &sid, false));
                }
                let (conn, shared, hooks) = (conn.clone(), shared.clone(), hooks.clone());
                jobs.spawn(async move {
                    if let Err(e) = init_session(&conn, &shared, &sid, &hooks).await {
                        crate::debug(&format!("tab setup failed: {e:#}"));
                    }
                });
                return;
            }
            let Some(parent) = ev.session_id else { return };
            let child = str_of(&p["sessionId"]);
            crate::debug(&format!("frame session for {}", p["targetInfo"]["url"]));
            if p["targetInfo"]["type"] != "iframe" {
                let conn = conn.clone();
                jobs.spawn(async move {
                    let _ = conn.call(Some(&child), "Runtime.runIfWaitingForDebugger", json!({})).await;
                });
                return;
            }
            {
                let mut st = shared.lock().unwrap();
                let Some(tab) = st.tab_of(&parent) else { return };
                st.sessions.insert(child.clone(), SessInfo::new(&tab));
                // The frame's id is its target id; it now lives in the new session.
                let frame_id = str_of(&p["targetInfo"]["targetId"]);
                let f = st.frames.entry(frame_id).or_insert_with(|| Frame::new(&child, None, &tab));
                f.session = child.clone();
                f.ctx = None;
            }
            let (conn, shared, hooks) = (conn.clone(), shared.clone(), hooks.clone());
            jobs.spawn(async move {
                if let Err(e) = init_session(&conn, &shared, &child, &hooks).await {
                    crate::debug(&format!("frame session setup failed: {e:#}"));
                }
            });
        }
        "Target.targetCrashed" | "Inspector.targetCrashed" => {
            let mut st = shared.lock().unwrap();
            let target = p["targetId"]
                .as_str()
                .map(String::from)
                .or_else(|| ev.session_id.as_deref().and_then(|sid| st.tab_of(sid)));
            if let Some(target) = target
                && st.tabs.iter().any(|t| t.target_id == target)
                && !st.crashed.contains(&target)
            {
                st.crashed.push(target);
                st.revision += 1;
            }
        }
        "Target.detachedFromTarget" => {
            let sid = str_of(&p["sessionId"]);
            let mut st = shared.lock().unwrap();
            st.sessions.remove(&sid);
            st.frames.retain(|_, f| f.session != sid);
        }
        "Target.targetCreated" => {
            let info = &p["targetInfo"];
            if info["type"] != "page" {
                return;
            }
            let mut st = shared.lock().unwrap();
            let opener = info["openerId"].as_str().unwrap_or_default();
            if st.tabs.iter().any(|t| t.target_id == opener) {
                st.popups.push(str_of(&info["targetId"]));
            }
        }
        "Target.targetDestroyed" => {
            let id = str_of(&p["targetId"]);
            let mut st = shared.lock().unwrap();
            if st.tabs.iter().any(|t| t.target_id == id) {
                st.remove_tab(&id);
                st.notices.push("a tab was closed".into());
            }
            st.popups.retain(|t| *t != id);
        }
        "Network.requestWillBeSent" | "Network.loadingFinished" | "Network.loadingFailed" => {
            let Some(sid) = ev.session_id else { return };
            let mut st = shared.lock().unwrap();
            let Some(sess) = st.sessions.get_mut(&sid) else { return };
            let id = str_of(&p["requestId"]);
            if ev.method == "Network.requestWillBeSent" {
                if sess.requests.len() < 5000 {
                    let info = (str_of(&p["request"]["method"]), str_of(&p["request"]["url"]), str_of(&p["type"]));
                    sess.requests.insert(id.clone(), info);
                }
                if can_change_content(p) {
                    sess.inflight.insert(id, Instant::now());
                    sess.last_network = Some(Instant::now());
                }
                return;
            }
            // A frame from another site is loaded by its parent but reported
            // finished by the frame's own session, so look in every session.
            let now = Instant::now();
            let mut info = None;
            for (sess_id, sess) in st.sessions.iter_mut() {
                if sess.inflight.remove(&id).is_some() {
                    sess.last_network = Some(now);
                }
                if let Some(i) = sess.requests.remove(&id) {
                    info = Some((sess_id.clone(), i));
                }
            }
            if ev.method == "Network.loadingFailed"
                && let Some((owner, (method, url, kind))) = info
                && let Some(entry) = devlog::network_failure(&method, &url, &kind, p)
                && let Some(tab) = st.tab_for_session(&owner)
            {
                tab.log.push(entry);
            }
        }
        "Network.responseReceived" => {
            let status = p["response"]["status"].as_i64().unwrap_or(0);
            let url = p["response"]["url"].as_str().unwrap_or_default();
            if status < 400 || devlog::is_default_favicon(url) {
                return;
            }
            let Some(sid) = ev.session_id else { return };
            let mut st = shared.lock().unwrap();
            let id = str_of(&p["requestId"]);
            let method = st.sessions.values().find_map(|s| s.requests.get(&id)).map(|r| r.0.clone());
            let entry = devlog::http_error(
                method.as_deref().unwrap_or("GET"),
                url,
                status,
                p["type"].as_str().unwrap_or_default(),
            );
            if let Some(tab) = st.tab_for_session(&sid) {
                tab.log.push(entry);
            }
        }
        "Runtime.consoleAPICalled" | "Runtime.exceptionThrown" | "Log.entryAdded" => {
            let Some(sid) = ev.session_id else { return };
            let mut st = shared.lock().unwrap();
            let Some(tab) = st.tab_for_session(&sid).filter(|t| t.dev) else { return };
            let entry = match ev.method.as_str() {
                "Runtime.consoleAPICalled" => Some(devlog::console_entry(p)),
                "Runtime.exceptionThrown" => Some(devlog::exception_entry(p)),
                _ => devlog::log_entry(p),
            };
            if let Some(e) = entry {
                tab.log.push(e);
            }
        }
        "Page.frameAttached" => {
            let Some(sid) = ev.session_id else { return };
            let mut st = shared.lock().unwrap();
            let Some(tab) = st.tab_of(&sid) else { return };
            let parent = p["parentFrameId"].as_str().map(String::from);
            st.frames.entry(str_of(&p["frameId"])).or_insert_with(|| Frame::new(&sid, parent, &tab));
        }
        "Page.frameDetached" => {
            let Some(sid) = ev.session_id else { return };
            // "swap" means the frame moved to its own process, not that it left.
            if p["reason"] == "swap" {
                return;
            }
            let mut st = shared.lock().unwrap();
            let id = str_of(&p["frameId"]);
            if st.frames.get(&id).is_some_and(|f| f.session == sid) {
                st.frames.remove(&id);
            }
        }
        "Page.frameNavigated" => {
            let Some(sid) = ev.session_id else { return };
            let mut st = shared.lock().unwrap();
            let Some(tab) = st.tab_of(&sid) else { return };
            let frame = &p["frame"];
            let id = str_of(&frame["id"]);
            let parent = frame["parentId"].as_str().map(String::from);
            let f = st.frames.entry(id).or_insert_with(|| Frame::new(&sid, parent.clone(), &tab));
            if f.session != sid {
                return;
            }
            // A new document: our isolated world is gone.
            f.ctx = None;
            f.url = str_of(&frame["url"]);
            if parent.is_none()
                && let Some(t) = st.tab_mut(&tab)
            {
                t.blocked = 0;
            }
        }
        _ => {}
    }
}

/// A page's response, paused before the browser sees it: notice pages that
/// ask for payment, and report settlement of pages we paid for.
fn response_paused(
    jobs: &mut JoinSet<()>,
    conn: &Connection,
    shared: &Arc<Mutex<Shared>>,
    hooks: &Hooks,
    sid: String,
    p: &Value,
) {
    let request_id = p["requestId"].as_str().unwrap_or_default().to_string();
    let url = p["request"]["url"].as_str().unwrap_or_default().to_string();
    let status = p["responseStatusCode"].as_u64().unwrap_or(0);
    let headers: Vec<(String, String)> = p["responseHeaders"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|h| {
            (h["name"].as_str().unwrap_or_default().to_lowercase(), h["value"].as_str().unwrap_or_default().to_string())
        })
        .collect();
    let main_doc = {
        let st = shared.lock().unwrap();
        st.frames.get(p["frameId"].as_str().unwrap_or_default()).is_some_and(|f| f.parent.is_none())
    };
    {
        let mut st = shared.lock().unwrap();
        if main_doc && st.paid.remove(&url).is_some() {
            let note = match settlement(&headers) {
                Some(tx) => format!("the payment was accepted (transaction {tx})"),
                None if status == 402 => "the site did not accept the payment".to_string(),
                None => format!("the page loaded after paying (status {status})"),
            };
            st.notices.push(note);
        }
    }
    let wants_payment = status == 402 && main_doc && hooks.wallet.is_some();
    let (conn, shared) = (conn.clone(), shared.clone());
    jobs.spawn(async move {
        let s = Some(sid.as_str());
        if wants_payment {
            let body = conn.call(s, "Fetch.getResponseBody", json!({ "requestId": request_id })).await.ok();
            let text = body
                .map(|b| {
                    let raw = b["body"].as_str().unwrap_or_default();
                    if b["base64Encoded"] == true {
                        use base64::Engine as _;
                        String::from_utf8_lossy(
                            &base64::engine::general_purpose::STANDARD.decode(raw).unwrap_or_default(),
                        )
                        .into_owned()
                    } else {
                        raw.to_string()
                    }
                })
                .unwrap_or_default();
            shared.lock().unwrap().payment_required = Some(PaymentRequired { url, headers, body: text });
        }
        if conn.call(s, "Fetch.continueResponse", json!({ "requestId": request_id })).await.is_err() {
            let _ = conn.call(s, "Fetch.continueRequest", json!({ "requestId": request_id })).await;
        }
    });
}

/// The transaction id in an x402 settlement header, if any.
fn settlement(headers: &[(String, String)]) -> Option<String> {
    use base64::Engine as _;
    let (_, v) = headers.iter().find(|(k, _)| k == "x-payment-response" || k == "payment-response")?;
    let json: Value = serde_json::from_slice(&base64::engine::general_purpose::STANDARD.decode(v.trim()).ok()?).ok()?;
    json["transaction"].as_str().map(String::from)
}

/// A web3 app in the page called the wallet. The origin comes from the
/// browser's own record of the tab's page, never from the page.
fn wallet_call(
    jobs: &mut JoinSet<()>,
    conn: &Connection,
    shared: &Arc<Mutex<Shared>>,
    w: &WalletHook,
    sid: String,
    p: &Value,
) {
    let origin = {
        let st = shared.lock().unwrap();
        let Some(sess) = st.sessions.get(&sid) else { return };
        // Only tab pages have a wallet, not embedded frames.
        if !st.tabs.iter().any(|t| t.session == sid) {
            return;
        }
        st.frames.get(&sess.root_frame).map(|f| origin_of(&f.url)).unwrap_or_default()
    };
    let Ok(payload) = serde_json::from_str::<Value>(p["payload"].as_str().unwrap_or_default()) else { return };
    let ctx = p["executionContextId"].clone();
    let id = payload["id"].as_u64().unwrap_or(0);
    let (conn, shared, provider, resolve) = (conn.clone(), shared.clone(), w.provider.clone(), w.resolve.clone());
    {
        let mut st = shared.lock().unwrap();
        st.wallet_busy += 1;
        st.wallet_last = Some(Instant::now());
    }
    jobs.spawn(async move {
        crate::debug(&format!("wallet request from {origin}: {}", payload["method"]));
        let (ok, value) = match provider.request(&origin, payload).await {
            Ok(v) => (true, v),
            Err(e) => (false, serde_json::from_str(&e).unwrap_or_else(|_| json!({ "code": -32603, "message": e }))),
        };
        let expr = format!("window[{}]({id}, {ok}, {value})", json!(resolve));
        let _ = conn.call(Some(&sid), "Runtime.evaluate", json!({ "expression": expr, "contextId": ctx })).await;
        let mut st = shared.lock().unwrap();
        st.wallet_busy = st.wallet_busy.saturating_sub(1);
        st.wallet_last = Some(Instant::now());
    });
}

fn origin_of(url: &str) -> String {
    match url.split_once("://") {
        Some((scheme, rest)) => format!("{scheme}://{}", rest.split(['/', '?', '#']).next().unwrap_or_default()),
        None => url.to_string(),
    }
}

/// Whether a request (a `Network.requestWillBeSent` event) can change what
/// the agent sees, so the page is not ready until it finishes. Streams,
/// media, images, fonts, beacons, reports and prefetches cannot, and
/// `blob:`/`data:` URLs are read from memory, not the network.
fn can_change_content(p: &Value) -> bool {
    let url = p["request"]["url"].as_str().unwrap_or_default();
    if url.starts_with("blob:") || url.starts_with("data:") {
        return false;
    }
    if is_telemetry(url) {
        return false;
    }
    // `<link rel=prefetch>` is reported as "Other"; its header gives it away.
    let headers = p["request"]["headers"].as_object();
    if headers
        .into_iter()
        .flatten()
        .any(|(k, v)| k.eq_ignore_ascii_case("sec-purpose") && v.as_str().is_some_and(|v| v.starts_with("prefetch")))
    {
        return false;
    }
    !matches!(
        p["type"].as_str(),
        Some(
            "WebSocket"
                | "EventSource"
                | "Media"
                | "Image"
                | "Font"
                | "Ping"
                | "CSPViolationReport"
                | "Prefetch"
                | "Manifest"
        )
    )
}

/// Usage and error reporting, recognised by a whole word in the host or path
/// (never the query, which may quote anything). Pages keep sending these long
/// after their content is in.
fn is_telemetry(url: &str) -> bool {
    const WORDS: [&str; 12] = [
        "telemetry",
        "analytics",
        "beacon",
        "beacons",
        "csp-report",
        "csp-report-uri",
        "csp_report",
        "js_errors",
        "rum",
        "unagi",
        "sentry",
        "metrics",
    ];
    let Some((_, rest)) = url.split_once("://") else { return false };
    let place = rest.split(['?', '#']).next().unwrap_or_default();
    let (host, path) = place.split_once('/').unwrap_or((place, ""));
    // The site's own name (example.com) is not a hint: analytics.google.com's
    // pages would never be waited for. Only labels in front of it are.
    let labels: Vec<&str> = host.split(':').next().unwrap_or_default().split('.').collect();
    let sub = &labels[..labels.len().saturating_sub(2)];
    let known = |w: &str| WORDS.iter().any(|t| w.eq_ignore_ascii_case(t));
    sub.iter().any(|w| known(w))
        || path.split('/').any(|w| matches!(w, "csp-report" | "csp-report-uri" | "js_errors" | "beacon" | "telemetry"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telemetry_is_told_from_content() {
        for u in [
            "https://unagi.amazon.com/1/events/com.amazon.csm.csa.prod",
            "https://nellie.booking.com/csp-report-uri?type=block",
            "https://www.booking.com/js_errors",
            "https://analytics.shop.example/v1",
        ] {
            assert!(is_telemetry(u), "{u}");
        }
        for u in [
            "https://www.booking.com/dml/graphql?lang=en-gb",
            "https://shop.example/api/search?q=telemetry",
            "https://shop.example/blog/analytics",
            "https://sentry.io/api/issues",
            "http://127.0.0.1:3000/api/metrics",
            "https://spectrum.example.com/api",
        ] {
            assert!(!is_telemetry(u), "{u}");
        }
    }

    #[test]
    fn only_content_requests_hold_up_readiness() {
        let req = |kind: &str, url: &str| json!({ "type": kind, "request": { "url": url } });
        assert!(can_change_content(&req("Fetch", "https://a.test/api")));
        assert!(can_change_content(&req("Script", "https://a.test/app.js")));
        assert!(can_change_content(&req("Document", "https://a.test/")));
        assert!(can_change_content(&req("Stylesheet", "https://a.test/s.css")));
        assert!(!can_change_content(&req("Ping", "https://telemetry.a.test/")));
        assert!(!can_change_content(&req("Image", "https://a.test/hero.jpg")));
        assert!(!can_change_content(&req("Font", "https://a.test/f.woff2")));
        assert!(!can_change_content(&req("Script", "blob:https://a.test/1234")));
        assert!(!can_change_content(&req("Fetch", "data:text/plain,hi")));
        let prefetch = json!({ "type": "Other", "request": { "url": "https://a.test/next", "headers": { "Sec-Purpose": "prefetch" } } });
        assert!(!can_change_content(&prefetch));
    }
}
