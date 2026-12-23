//! One browser for several agents. Each session gets its own browser context
//! (cookies, storage, tabs, cache) and its own connection, so sessions can't
//! see each other, and another session costs a tab instead of a whole browser.

use std::sync::Arc;

use anyhow::{Context, Result};
use b4ai_blocklist::Blocker;
use b4ai_cdp::{Browser, LaunchOptions};
use tokio::sync::Mutex;

use crate::recovery::Source;
use crate::{ChromiumBackend, Config, load_blocker};

pub struct SharedBrowser {
    opts: LaunchOptions,
    /// Attach to this browser instead of starting one.
    remote: Option<String>,
    browser: Mutex<Option<Browser>>,
    blocker: tokio::sync::OnceCell<Option<Arc<Blocker>>>,
}

impl SharedBrowser {
    /// Nothing starts until the first session.
    pub fn new(opts: LaunchOptions, remote: Option<String>) -> Arc<Self> {
        Arc::new(Self { opts, remote, browser: Mutex::new(None), blocker: Default::default() })
    }

    /// The running browser's address. Starts it, or starts it again if it died.
    pub(crate) async fn address(&self) -> Result<String> {
        if let Some(url) = &self.remote {
            return Ok(url.clone());
        }
        let mut slot = self.browser.lock().await;
        if let Some(b) = slot.as_ref()
            && !b.conn.is_closed()
        {
            return Ok(b.ws_url.clone());
        }
        if let Some(dead) = slot.take() {
            dead.close().await;
        }
        let b = Browser::launch(self.opts.clone()).await?;
        let url = b.ws_url.clone();
        *slot = Some(b);
        Ok(url)
    }

    /// A new, separate session.
    pub async fn session(self: &Arc<Self>, cfg: Config) -> Result<ChromiumBackend> {
        let (url, blocker) = tokio::join!(self.address(), self.blocker.get_or_init(|| load_blocker(&cfg)));
        let browser = Browser::connect(&url?).await.context("connecting to the shared browser")?;
        ChromiumBackend::attach(browser, cfg.clone(), blocker.clone(), Source::Shared(self.clone()), false).await
    }

    pub async fn close(&self) {
        if let Some(b) = self.browser.lock().await.take() {
            b.close().await;
        }
    }
}
