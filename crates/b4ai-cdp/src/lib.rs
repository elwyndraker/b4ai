//! A small Chrome DevTools Protocol (CDP) client.
//!
//! We talk CDP directly over a websocket instead of using a large generated
//! binding. Any engine that speaks CDP (Chromium, chrome-headless-shell,
//! Lightpanda) can be driven by this crate.

mod launch;

pub use launch::{Browser, HEADLESS_SHELL, LaunchOptions, browsers_dir, find_chrome};

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::{Semaphore, broadcast, mpsc, oneshot};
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

const MAX_COMMANDS: usize = 256;
const EVENT_CAPACITY: usize = 8192;

// Remove the waiter even if a caller cancels the future.
struct Waiter<'a>(&'a Pending, u64);
impl Drop for Waiter<'_> {
    fn drop(&mut self) {
        self.0.lock().unwrap().remove(&self.1);
    }
}

struct Inner {
    transport: tokio::task::JoinHandle<()>,
    slots: Semaphore,
    next_id: AtomicU64,
    tx: mpsc::Sender<(u64, Message)>,
    pending: Pending,
    events: broadcast::Sender<Event>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.transport.abort();
    }
}

impl Connection {
    pub fn is_closed(&self) -> bool {
        self.inner.tx.is_closed()
    }

    pub(crate) async fn shutdown(&self) {
        self.inner.transport.abort();
        self.closed().await;
    }

    pub async fn closed(&self) {
        self.inner.tx.closed().await;
    }

    /// Connect to a CDP websocket endpoint such as `ws://127.0.0.1:9222/devtools/browser/...`.
    pub async fn connect(ws_url: &str) -> Result<Self> {
        let (ws, _) = tokio_tungstenite::connect_async(ws_url)
            .await
            .with_context(|| format!("connecting to CDP endpoint {ws_url}"))?;
        let (mut sink, mut stream) = ws.split();
        let (tx, mut rx) = mpsc::channel::<(u64, Message)>(MAX_COMMANDS);
        let pending: Pending = Arc::default();
        let (events, _) = broadcast::channel(EVENT_CAPACITY);

        // Writer: everything we send goes through one task.
        let queued = pending.clone();
        let write = async move {
            while let Some((id, msg)) = rx.recv().await {
                // Do not start a queued command after its caller has gone away.
                if !queued.lock().unwrap().contains_key(&id) {
                    continue;
                }
                if sink.send(msg).await.is_err() {
                    break;
                }
            }
        };

        // Reader: route responses to their callers and broadcast events.
        let reader_pending = pending.clone();
        let reader_events = events.clone();
        let read = async move {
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
                    if let Some(waiter) = reader_pending.lock().unwrap().remove(&id) {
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
        };

        // End both halves together. Dropping the receiver wakes callers even if
        // the remote endpoint never sends a close frame.
        let transport = tokio::spawn(async move {
            tokio::select! { _=write=>{}, _=read=>{} }
        });
        Ok(Self {
            inner: Arc::new(Inner {
                next_id: AtomicU64::new(1),
                tx,
                pending,
                events,
                transport,
                slots: Semaphore::new(MAX_COMMANDS),
            }),
        })
    }

    /// Send a command and wait for its result. `session` targets a page
    /// session (flat mode); `None` targets the browser itself.
    pub async fn call(&self, session: Option<&str>, method: &str, params: Value) -> Result<Value> {
        let _slot = self.inner.slots.try_acquire().context("CDP command capacity reached, command was not sent")?;
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let mut msg = json!({ "id": id, "method": method, "params": params });
        if let Some(s) = session {
            msg["sessionId"] = json!(s);
        }
        let (waiter_tx, waiter_rx) = oneshot::channel();
        self.inner.pending.lock().unwrap().insert(id, waiter_tx);
        let _cleanup = Waiter(&self.inner.pending, id);
        self.inner.tx.try_send((id, Message::Text(msg.to_string().into()))).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => anyhow!("CDP queue full, command was not sent"),
            mpsc::error::TrySendError::Closed(_) => {
                anyhow!("browser disconnected before {method}, take a new snapshot")
            }
        })?;
        tokio::select! {
            biased;
            reply=waiter_rx=>reply.context("CDP response cancelled")?.with_context(||format!("CDP {method}")),
            _=self.closed()=>bail!("browser disconnected during {method}, outcome unknown. Take a new snapshot before continuing"),
            _=tokio::time::sleep(CALL_TIMEOUT)=>bail!("CDP {method} timed out after {}s, outcome unknown",CALL_TIMEOUT.as_secs()),
        }
    }

    /// Receive every event from now on. Filter by `session_id` yourself.
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.inner.events.subscribe()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn bounded_calls_cancel_cleanly_and_wake_on_disconnect() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let peer = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            tokio_tungstenite::accept_async(stream).await.unwrap()
        });
        let conn = Connection::connect(&url).await.unwrap();
        let mut ws = peer.await.unwrap();
        let mut requests = Vec::new();
        for _ in 0..MAX_COMMANDS {
            let mut call = Box::pin(conn.call(None, "Browser.getVersion", json!({})));
            assert!(call.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop())).is_pending());
            requests.push(call);
        }
        assert!(conn.call(None, "Browser.getVersion", json!({})).await.unwrap_err().to_string().contains("capacity"));
        let last = requests.pop().unwrap();
        drop(requests);
        assert_eq!(conn.inner.pending.lock().unwrap().len(), 1);
        ws.close(None).await.unwrap();
        let err = tokio::time::timeout(Duration::from_secs(2), last).await.unwrap().unwrap_err();
        assert!(err.to_string().contains("disconnected"));
        assert!(conn.inner.pending.lock().unwrap().is_empty());
    }
}
