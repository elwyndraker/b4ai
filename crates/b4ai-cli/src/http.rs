//! `b4ai mcp --port`: MCP over HTTP (the "streamable HTTP" transport), one
//! separate browsing session per client, all in one browser.
//!
//! The first `initialize` starts a session and returns its id in the
//! `Mcp-Session-Id` header. Clients that send the same id share a session.

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::BrowserArgs;
use crate::mcp::{Client, Server};

const SESSION: &str = "mcp-session-id";
/// A session nobody has used for this long is closed.
const IDLE: Duration = Duration::from_secs(30 * 60);
const TOKEN_VAR: &str = "B4AI_TOKEN";

struct HttpSession {
    /// Calls in one session run one at a time, like clicks in one window.
    server: tokio::sync::Mutex<Server>,
    client: Arc<Client>,
    used: Mutex<Instant>,
}

struct App {
    args: BrowserArgs,
    host: IpAddr,
    token: Option<String>,
    max_sessions: usize,
    sessions: Mutex<HashMap<String, Arc<HttpSession>>>,
}

pub async fn run(mut args: BrowserArgs, host: IpAddr, port: u16, max_sessions: usize) -> Result<()> {
    anyhow::ensure!(
        args.profile.is_none(),
        "--profile can't be used with --port: every session starts with its own empty profile"
    );
    let token = std::env::var(TOKEN_VAR).ok().filter(|t| !t.is_empty());
    anyhow::ensure!(
        host.is_loopback() || token.is_some(),
        "listening on {host} lets other computers use this browser. Set {TOKEN_VAR} to a long random secret first; \
         clients send it as `Authorization: Bearer <secret>`"
    );
    let shared = args.share();
    args.client_asks_first = true;
    let app = Arc::new(App { args, host, token, max_sessions, sessions: Mutex::default() });
    let listener =
        tokio::net::TcpListener::bind((host, port)).await.with_context(|| format!("listening on {host}:{port}"))?;
    eprintln!("b4ai: MCP server on http://{}/mcp (Ctrl+C stops it)", listener.local_addr()?);

    let sweeper = tokio::spawn(sweep(app.clone()));
    let result = axum::serve(listener, router(app.clone())).with_graceful_shutdown(stop_signal());
    // Open event streams would hold a graceful stop back forever.
    tokio::select! {
        r = result => r?,
        _ = async { stop_signal().await; tokio::time::sleep(Duration::from_secs(2)).await } => {}
    }
    sweeper.abort();
    let left: Vec<_> = app.sessions.lock().unwrap().drain().map(|(_, s)| s).collect();
    for s in left {
        close(s).await;
    }
    shared.close().await;
    Ok(())
}

pub async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term.recv() => {} }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

fn router(app: Arc<App>) -> Router {
    Router::new().route("/mcp", post(message).delete(end)).layer(DefaultBodyLimit::max(4 << 20)).with_state(app)
}

async fn sweep(app: Arc<App>) {
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
        let idle: Vec<_> = {
            let mut all = app.sessions.lock().unwrap();
            // One that is busy (held by a call) is in use, however long it takes.
            let ids: Vec<String> = all
                .iter()
                .filter(|(_, s)| s.used.lock().unwrap().elapsed() > IDLE && s.server.try_lock().is_ok())
                .map(|(id, _)| id.clone())
                .collect();
            ids.iter().filter_map(|id| all.remove(id)).collect()
        };
        for s in idle {
            close(s).await;
        }
    }
}

async fn close(s: Arc<HttpSession>) {
    // A call that is still running gets a moment to finish.
    if let Ok(mut server) = tokio::time::timeout(Duration::from_secs(5), s.server.lock()).await {
        server.close().await;
    }
}

fn error(status: StatusCode, message: &str) -> Response {
    let body = json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32600, "message": message } });
    (status, axum::Json(body)).into_response()
}

/// Any website open in the user's own browser can send requests to
/// localhost. Browsers say where such a request comes from (`Origin`), and
/// which name they looked up (`Host`), so both must be this computer.
fn refuse(app: &App, headers: &HeaderMap) -> Option<Response> {
    let get = |h: header::HeaderName| headers.get(h).map(|v| v.to_str().unwrap_or("?"));
    if let Some(origin) = get(header::ORIGIN)
        && !origin.split_once("://").is_some_and(|(_, host)| is_local(host))
    {
        return Some(error(StatusCode::FORBIDDEN, "requests from websites are not accepted"));
    }
    match &app.token {
        Some(token) => {
            let given = get(header::AUTHORIZATION).and_then(|a| a.strip_prefix("Bearer ")).unwrap_or_default();
            if !same(given.as_bytes(), token.as_bytes()) {
                return Some(error(StatusCode::UNAUTHORIZED, "wrong or missing token"));
            }
        }
        None => {
            let host = get(header::HOST).unwrap_or_default();
            if !is_local(host) && host_only(host) != app.host.to_string() {
                return Some(error(StatusCode::FORBIDDEN, "unexpected Host header"));
            }
        }
    }
    None
}

fn host_only(host: &str) -> &str {
    if let Some(v6) = host.strip_prefix('[') {
        return v6.split(']').next().unwrap_or_default();
    }
    host.split(':').next().unwrap_or_default()
}

fn is_local(host: &str) -> bool {
    let h = host_only(host);
    h == "localhost" || h.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Compares without stopping at the first difference.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

fn find(app: &App, headers: &HeaderMap) -> Result<(String, Arc<HttpSession>), Box<Response>> {
    let Some(id) = headers.get(SESSION).and_then(|v| v.to_str().ok()) else {
        return Err(Box::new(error(StatusCode::BAD_REQUEST, "missing Mcp-Session-Id; send initialize first")));
    };
    let found = app.sessions.lock().unwrap().get(id).cloned();
    match found {
        Some(s) => {
            *s.used.lock().unwrap() = Instant::now();
            Ok((id.to_string(), s))
        }
        None => Err(Box::new(error(StatusCode::NOT_FOUND, "this session has ended; initialize again"))),
    }
}

async fn end(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if let Some(r) = refuse(&app, &headers) {
        return r;
    }
    let (id, s) = match find(&app, &headers) {
        Ok(found) => found,
        Err(r) => return *r,
    };
    app.sessions.lock().unwrap().remove(&id);
    close(s).await;
    StatusCode::NO_CONTENT.into_response()
}

async fn message(State(app): State<Arc<App>>, headers: HeaderMap, body: Bytes) -> Response {
    if let Some(r) = refuse(&app, &headers) {
        return r;
    }
    // A JSON type is required: web pages can't send it here without asking first.
    let is_json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|t| t.split(';').next().unwrap_or_default().trim().eq_ignore_ascii_case("application/json"));
    if !is_json {
        return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "send application/json");
    }
    let msg: Value = match serde_json::from_slice(&body) {
        Ok(v @ Value::Object(_)) => v,
        _ => return error(StatusCode::BAD_REQUEST, "expected one JSON-RPC message"),
    };

    if msg["method"] == "initialize" && !headers.contains_key(SESSION) {
        return start(&app, msg).await;
    }
    let (_, session) = match find(&app, &headers) {
        Ok(found) => found,
        Err(r) => return *r,
    };
    if msg.get("method").is_none() {
        session.client.answered(msg);
        return StatusCode::ACCEPTED.into_response();
    }
    if msg.get("id").is_none() {
        return StatusCode::ACCEPTED.into_response();
    }

    let streams =
        headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()).is_some_and(|a| a.contains("text/event-stream"));
    let (tx, rx) = mpsc::unbounded_channel::<Value>();
    // Runs to the end even if the client hangs up, so an action is never cut in half.
    let call = tokio::spawn(async move {
        let mut server = session.server.lock().await;
        // Approval prompts go out on this call's own stream.
        session.client.stream_to(streams.then(|| tx.clone()));
        let reply = server.handle(msg).await.unwrap_or(Value::Null);
        session.client.stream_to(None);
        *session.used.lock().unwrap() = Instant::now();
        let _ = tx.send(reply);
    });
    if streams {
        let events = futures_util::stream::unfold(rx, |mut rx| async move {
            let v = rx.recv().await?;
            Some((Ok::<_, Infallible>(Event::default().event("message").data(v.to_string())), rx))
        });
        return Sse::new(events).keep_alive(KeepAlive::default()).into_response();
    }
    let mut rx = rx;
    let reply = rx.recv().await;
    if call.await.is_err() {
        return error(StatusCode::INTERNAL_SERVER_ERROR, "the call failed unexpectedly");
    }
    axum::Json(reply.unwrap_or(Value::Null)).into_response()
}

async fn start(app: &Arc<App>, msg: Value) -> Response {
    let client = Arc::new(Client::http());
    let mut server = Server::new(app.args.clone(), client.clone());
    let reply = server.handle(msg).await;
    let mut raw = [0u8; 16];
    if getrandom::fill(&mut raw).is_err() {
        return error(StatusCode::INTERNAL_SERVER_ERROR, "no random numbers available");
    }
    let id: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    {
        let mut all = app.sessions.lock().unwrap();
        if all.len() >= app.max_sessions {
            return error(StatusCode::SERVICE_UNAVAILABLE, "too many open sessions (see --max-sessions)");
        }
        let session = HttpSession { server: tokio::sync::Mutex::new(server), client, used: Mutex::new(Instant::now()) };
        all.insert(id.clone(), Arc::new(session));
    }
    ([(SESSION, id)], axum::Json(reply.unwrap_or(Value::Null))).into_response()
}

/// For tests: serve on a free port of this computer.
#[cfg(test)]
async fn spawn(args: BrowserArgs, max_sessions: usize) -> std::net::SocketAddr {
    let host = IpAddr::from([127, 0, 0, 1]);
    let app = Arc::new(App { args, host, token: None, max_sessions, sessions: Mutex::default() });
    let listener = tokio::net::TcpListener::bind((host, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(app)).await });
    addr
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Peer {
        http: reqwest::Client,
        url: String,
        id: Option<String>,
    }

    impl Peer {
        async fn connect(addr: std::net::SocketAddr, caps: Value) -> (Self, reqwest::StatusCode) {
            let mut p = Self { http: reqwest::Client::new(), url: format!("http://{addr}/mcp"), id: None };
            let r = p
                .post(
                    json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":caps}}),
                    "application/json",
                )
                .await;
            p.id = r.headers().get(SESSION).map(|v| v.to_str().unwrap().to_string());
            (p, r.status())
        }

        async fn post(&self, msg: Value, accept: &str) -> reqwest::Response {
            let mut r = self.http.post(&self.url).header("accept", accept).json(&msg);
            if let Some(id) = &self.id {
                r = r.header(SESSION, id);
            }
            r.send().await.unwrap()
        }

        async fn tool(&self, name: &str, args: Value) -> String {
            let msg = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":name,"arguments":args}});
            let v: Value = self.post(msg, "application/json").await.json().await.unwrap();
            v["result"]["content"][0]["text"].as_str().unwrap_or_default().to_string()
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn websites_and_strangers_are_refused() {
        let Some(args) = crate::test_args() else { return };
        let addr = spawn(args, 1).await;
        let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
        let http = reqwest::Client::new();
        let send =
            |h: &'static str, v: &'static str| http.post(format!("http://{addr}/mcp")).json(&init).header(h, v).send();
        assert_eq!(send("origin", "https://evil.example").await.unwrap().status(), 403);
        assert_eq!(send("origin", "null").await.unwrap().status(), 403);
        assert_eq!(send("origin", "http://localhost.evil.example").await.unwrap().status(), 403);
        // DNS rebinding: a website's name that points at this computer.
        assert_eq!(send("host", "evil.example").await.unwrap().status(), 403);
        let plain = http.post(format!("http://{addr}/mcp")).header("content-type", "text/plain").body(init.to_string());
        assert_eq!(plain.send().await.unwrap().status(), 415);

        let (mut first, status) = Peer::connect(addr, json!({})).await;
        assert_eq!(status, 200);
        let (_, full) = Peer::connect(addr, json!({})).await;
        assert_eq!(full, 503, "--max-sessions");
        let real = first.id.replace("made-up".into());
        let ping = json!({"jsonrpc":"2.0","id":3,"method":"ping"});
        assert_eq!(first.post(ping.clone(), "*/*").await.status(), 404);
        first.id = real;
        assert_eq!(first.post(ping, "*/*").await.status(), 200);
    }

    /// Two clients at once in one browser: own pages, and an approval prompt
    /// goes to the client whose action it is.
    #[tokio::test(flavor = "multi_thread")]
    async fn clients_get_separate_sessions_and_their_own_prompts() {
        let Some(mut args) = crate::test_args() else { return };
        let shared = args.share();
        let addr = spawn(args, 4).await;
        let ((a, _), (b, _)) =
            tokio::join!(Peer::connect(addr, json!({"elicitation":{}})), Peer::connect(addr, json!({})));
        assert_ne!(a.id, b.id);
        let page = |t: &str| json!({"url": format!("data:text/html,<title>{t}</title><button onclick=\"document.title='paid'\">Pay now</button>")});
        let (pa, pb) =
            tokio::join!(a.tool("browser_navigate", page("Alpha")), b.tool("browser_navigate", page("Beta")));
        assert!(pa.contains("title: Alpha") && pb.contains("title: Beta"), "{pa}\n{pb}");
        assert!(a.tool("browser_snapshot", json!({})).await.contains("title: Alpha"));

        // b's client can't show prompts, so its payment is refused.
        assert!(b.tool("browser_click", json!({"id":1})).await.contains("needs a person's approval"));
        // a's is asked on the stream of its own call, and answers with a second request.
        let click = json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"browser_click","arguments":{"id":1}}});
        let mut stream = a.post(click, "application/json, text/event-stream").await;
        let mut text = String::new();
        while !text.contains("elicitation/create") {
            text += &String::from_utf8_lossy(&stream.chunk().await.unwrap().expect("a prompt"));
        }
        let ask: Value = serde_json::from_str(text.lines().find_map(|l| l.strip_prefix("data: ")).unwrap()).unwrap();
        let yes = json!({"jsonrpc":"2.0","id":ask["id"],"result":{"action":"accept","content":{"approve":true}}});
        assert_eq!(a.post(yes, "*/*").await.status(), 202);
        while let Some(chunk) = stream.chunk().await.unwrap() {
            text += &String::from_utf8_lossy(&chunk);
        }
        assert!(text.contains("approved by the user") && text.contains("paid"), "{text}");

        let gone = a.http.delete(&a.url).header(SESSION, a.id.as_deref().unwrap()).send().await.unwrap();
        assert_eq!(gone.status(), 204);
        assert!(b.tool("browser_snapshot", json!({})).await.contains("title: Beta"));
        shared.close().await;
    }
}
