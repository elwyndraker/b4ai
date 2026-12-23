//! A browser other programs drive over CDP, with our blocking in every tab.

use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use b4ai_cdp::{Browser, LaunchOptions};
use serde_json::json;

use crate::events::{self, EventLoop, Hooks, Shared};
use crate::{Config, load_blocker};

pub struct Served {
    browser: Browser,
    events: EventLoop,
    shared: Arc<Mutex<Shared>>,
}

impl Served {
    /// Start a browser whose CDP endpoint is on `port` of this computer.
    pub async fn start(mut opts: LaunchOptions, cfg: Config, port: u16) -> Result<Self> {
        // Chrome only says "timed out" when the port is taken.
        drop(std::net::TcpListener::bind(("127.0.0.1", port)).with_context(|| format!("port {port} is not free"))?);
        opts.extra_args.push(format!("--remote-debugging-port={port}"));
        let (browser, blocker) = tokio::join!(Browser::launch(opts), load_blocker(&cfg));
        let browser = browser?;
        let shared = Arc::new(Mutex::new(Shared::default()));
        let hooks = Arc::new(Hooks {
            blocker,
            domains: cfg.domains.filter(|d| !d.is_empty()),
            wallet: None,
            signer: cfg.identity,
            every_tab: true,
        });
        let events = events::spawn(browser.conn.clone(), shared.clone(), hooks);
        browser.conn.call(None, "Target.setDiscoverTargets", json!({ "discover": true })).await?;
        // New tabs wait until our blocking is in place.
        browser
            .conn
            .call(
                None,
                "Target.setAutoAttach",
                json!({ "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true,
                        "filter": [{ "type": "page" }] }),
            )
            .await?;
        Ok(Self { browser, events, shared })
    }

    /// What was blocked since the last call.
    pub fn take_notices(&self) -> Vec<String> {
        let mut st = self.shared.lock().unwrap();
        st.popups.clear();
        let all = std::mem::take(&mut st.notices);
        all.into_iter().filter(|n| n.starts_with("blocked")).collect()
    }

    pub async fn closed(&self) {
        self.browser.conn.closed().await;
    }

    pub async fn close(mut self) {
        self.events.shutdown().await;
        self.browser.close().await;
    }
}
