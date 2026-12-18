//! A small Chrome DevTools Protocol (CDP) client.
//!
//! We talk CDP directly over a websocket instead of using a large generated
//! binding. Any engine that speaks CDP (Chromium, chrome-headless-shell,
//! Lightpanda) can be driven by this crate.

mod launch;

pub use launch::{Browser, HEADLESS_SHELL, LaunchOptions, browsers_dir, find_chrome};

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::{Mutex, broadcast, mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

/// How long a single CDP call may take before we give up on it.
const CALL_TIMEOUT: Duration = Duration::from_secs(60);

/// An event pushed by the browser (for example `Network.requestWillBeSent`).
#[derive(Clone, Debug)]
pub struct Event {
    pub session_id: Option<String>,
    pub method: String,
    pub params: Value,
}

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>>;

/// A cheap-to-clone handle to one CDP websocket connection.
#[derive(Clone)]
pub struct Connection {
    inner: Arc<Inner>,
}

struct Inner {
    next_id: AtomicU64,
    tx: mpsc::UnboundedSender<Message>,
    pending: Pending,
    events: broadcast::Sender<Event>,
}

impl Connection {
    /// Connect to a CDP websocket endpoint such as `ws://127.0.0.1:9222/devtools/browser/...`.
    pub async fn connect(ws_url: &str) -> Result<Self> {
        let (ws, _) = tokio_tungstenite::connect_async(ws_url)
            .await
            .with_context(|| format!("connecting to CDP endpoint {ws_url}"))?;
        let (mut sink, mut stream) = ws.split();
        let (tx, mut rx) = mpsc::unbounded_channel::<Message>();
        let pending: Pending = Arc::default();
        let (events, _) = broadcast::channel(8192);

        // Writer: everything we send goes through one task.
        tokio::spawn(async move {
            while let Some(msg) = rx.recv().await {
                if sink.send(msg).await.is_err() {
                    break;
                }
            }
        });

        // Reader: route responses to their callers and broadcast events.
        let reader_pending = pending.clone();
        let reader_events = events.clone();
        tokio::spawn(async move {
            while let Some(Ok(msg)) = stream.next().await {
                let text = match msg {
                    Message::Text(t) => t,
                    Message::Close(_) => break,
                    _ => continue,
                };
                let Ok(v) = serde_json::from_str::<Value>(text.as_str()) else {
                    continue;
                };
                if let Some(id) = v.get("id").and_then(Value::as_u64) {
                    if let Some(waiter) = reader_pending.lock().await.remove(&id) {
                        let result = match v.get("error") {
                            Some(e) => Err(anyhow!(
                                "{}",
                                e.get("message").and_then(Value::as_str).unwrap_or("unknown CDP error")
                            )),
                            None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
                        };
                        let _ = waiter.send(result);
                    }
                } else if let Some(method) = v.get("method").and_then(Value::as_str) {
                    let _ = reader_events.send(Event {
                        session_id: v.get("sessionId").and_then(Value::as_str).map(String::from),
                        method: method.to_string(),
                        params: v.get("params").cloned().unwrap_or(Value::Null),
                    });
                }
            }
            for (_, waiter) in reader_pending.lock().await.drain() {
                let _ = waiter.send(Err(anyhow!("browser connection closed")));
            }
        });

        Ok(Self { inner: Arc::new(Inner { next_id: AtomicU64::new(1), tx, pending, events }) })
    }

    /// Send a command and wait for its result. `session` targets a page
    /// session (flat mode); `None` targets the browser itself.
    pub async fn call(&self, session: Option<&str>, method: &str, params: Value) -> Result<Value> {
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let mut msg = json!({ "id": id, "method": method, "params": params });
        if let Some(s) = session {
            msg["sessionId"] = json!(s);
        }
        let (waiter_tx, waiter_rx) = oneshot::channel();
        self.inner.pending.lock().await.insert(id, waiter_tx);
        if self.inner.tx.send(Message::Text(msg.to_string().into())).is_err() {
            self.inner.pending.lock().await.remove(&id);
            bail!("browser connection closed");
        }
        match tokio::time::timeout(CALL_TIMEOUT, waiter_rx).await {
            Ok(Ok(result)) => result.with_context(|| format!("CDP {method}")),
            Ok(Err(_)) => bail!("browser connection closed during {method}"),
            Err(_) => {
                self.inner.pending.lock().await.remove(&id);
                bail!("CDP {method} timed out after {}s", CALL_TIMEOUT.as_secs())
            }
        }
    }

    /// Receive every event from now on. Filter by `session_id` yourself.
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.inner.events.subscribe()
    }
}
