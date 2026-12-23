//! Recover only at operation boundaries. Never retry the interrupted operation.
use super::{Browser, ChromiumBackend, LaunchOptions};
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;

#[derive(Clone)]
pub(super) enum Source {
    Local(LaunchOptions),
    Remote(String),
    /// One browser for several sessions, each with its own context.
    Shared(std::sync::Arc<super::SharedBrowser>),
}

impl ChromiumBackend {
    pub(super) fn needs_recovery(&self) -> bool {
        let st = self.shared.lock().unwrap();
        self.conn.is_closed()
            || st.revision != self.revision
            || st.tabs.iter().any(|t| !st.sessions.contains_key(&t.session))
    }

    pub(super) fn ensure_current(&self) -> Result<()> {
        ensure!(
            !self.needs_recovery(),
            "browser state changed during this operation. Outcome unknown. Take a full snapshot before continuing"
        );
        Ok(())
    }

    pub(super) async fn before_action(&mut self) -> Result<()> {
        self.recover().await?;
        if let Some(reason) = self.recovery {
            bail!("{reason} New action withheld. Take a full snapshot before continuing.");
        }
        Ok(())
    }

    pub(super) async fn recover(&mut self) -> Result<()> {
        if self.conn.is_closed() {
            self.event_task.shutdown().await;
            // Reap the previous local process before reusing a persistent profile.
            if let Some(browser) = self.browser.take() {
                browser.close().await;
            }
            let browser = match &self.source {
                Source::Local(opts) => Browser::launch(opts.clone()).await.context("restarting Chromium")?,
                Source::Shared(shared) => {
                    Browser::connect(&shared.address().await?).await.context("reconnecting to the shared browser")?
                }
                Source::Remote(url) => Browser::connect(url).await.map_err(|_| {
                    anyhow::anyhow!("remote browser disconnected, could not reconnect to the configured endpoint")
                })?,
            };
            let mut replacement =
                Self::attach(browser, self.cfg.clone(), self.blocker.clone(), self.source.clone(), true).await?;
            replacement.recovery = Some(
                "Browser disconnected and recovered in a fresh tab. Prior outcome unknown. No action was replayed.",
            );
            *self = replacement;
        }
        let revision = self.shared.lock().unwrap().revision;
        if self.needs_recovery() {
            self.resync().await?;
            self.revision = revision;
            self.ensure_current()?;
        }
        Ok(())
    }

    async fn resync(&mut self) -> Result<()> {
        let targets = self.conn.call(None, "Target.getTargets", json!({})).await?;
        let infos = targets["targetInfos"].as_array().context("browser returned no target list")?;
        let live = |id: &str| infos.iter().any(|t| t["type"] == "page" && t["targetId"] == id);
        let (active, tabs, children, crashed) = {
            let st = self.shared.lock().unwrap();
            let active = st.current_tab().map(|t| t.target_id.clone());
            let tabs = st.tabs.iter().map(|t| (t.target_id.clone(), t.session.clone())).collect::<Vec<_>>();
            let children = st
                .sessions
                .iter()
                .filter(|(s, _)| !st.tabs.iter().any(|t| t.session == **s))
                .map(|(s, i)| (i.tab.clone(), s.clone()))
                .collect::<Vec<_>>();
            (active, tabs, children, st.crashed.clone())
        };
        let mut trees = Vec::new();
        let mut reattach = Vec::new();
        let mut gone = Vec::new();
        for (id, sid) in tabs.iter().chain(&children) {
            let main = tabs.iter().any(|(_, s)| s == sid);
            if !live(id) || crashed.contains(id) {
                if main {
                    gone.push(id.clone());
                }
                continue;
            }
            match self.conn.call(Some(sid), "Page.getFrameTree", json!({})).await {
                Ok(tree) if tree["frameTree"]["frame"]["id"].is_string() => {
                    trees.push((id.clone(), sid.clone(), tree["frameTree"].clone()))
                }
                _ if main => reattach.push(id.clone()),
                _ => {}
            }
        }
        {
            let mut st = self.shared.lock().unwrap();
            for id in gone.iter().chain(&reattach) {
                st.remove_tab(id);
            }
            st.frames.clear();
            st.frame_ranges.clear();
            st.sessions.retain(|s, _| trees.iter().any(|(_, sid, _)| sid == s));
            for (id, sid, tree) in &trees {
                let Some(info) = st.sessions.get_mut(sid) else { continue };
                info.inflight.clear();
                info.requests.clear();
                info.last_network = None;
                info.root_frame = tree["frame"]["id"].as_str().unwrap().to_owned();
                st.register_tree(sid, id, tree);
            }
            st.payment_required = None;
            st.pay_headers.clear();
            st.paid.clear();
            st.popups.retain(|id| live(id));
            for info in infos {
                let Some(id) = info["targetId"].as_str() else { continue };
                if info["type"] == "page"
                    && tabs.iter().any(|(t, _)| info["openerId"] == *t)
                    && !tabs.iter().any(|(t, _)| t == id)
                    && !st.popups.iter().any(|p| p == id)
                {
                    st.popups.push(id.to_owned());
                }
            }
        }
        for id in reattach {
            self.attach_tab(&id).await?;
        }
        {
            let mut st = self.shared.lock().unwrap();
            if let Some(pos) = st.tabs.iter().position(|t| Some(&t.target_id) == active.as_ref()) {
                st.current = pos;
            }
        }
        self.top().await?;
        self.shared.lock().unwrap().crashed.retain(|id| !crashed.contains(id));
        self.recovery = Some(if crashed.is_empty() {
            "Browser events were lost. Tabs and frames were refreshed. Previous outcome unknown. No action was replayed."
        } else {
            "A page crashed. Browser state was refreshed. Previous outcome unknown. No action was replayed."
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Action, Backend, Config, Mode};
    use std::time::Duration;

    async fn browser() -> Option<ChromiumBackend> {
        b4ai_cdp::find_chrome()?;
        let cfg = Config { block_ads: false, reject_cookies: false, ..Default::default() };
        Some(ChromiumBackend::launch_with_blocker(Default::default(), cfg, None).await.unwrap())
    }

    #[tokio::test]
    async fn reconciles_stale_frames_without_reloading() {
        let Some(mut b) = browser().await else { return };
        b.eval("document.body.innerHTML='<button>Still here</button>'; window.counter=1").await.unwrap();
        b.snapshot(Mode::Full, 5000).await.unwrap();
        {
            let mut st = b.shared.lock().unwrap();
            st.frames.clear();
            st.frame_ranges.insert(1, "lost".into());
        }
        // A deliberately tiny subscriber exercises the actual broadcast lag path.
        b.event_task.shutdown().await;
        let (tx, rx) = tokio::sync::broadcast::channel(1);
        for _ in 0..2 {
            tx.send(b4ai_cdp::Event { session_id: None, method: "Test.event".into(), params: json!({}) }).unwrap();
        }
        b.event_task = crate::events::spawn_with_receiver(b.conn.clone(), b.shared.clone(), b.hooks.clone(), rx);
        tokio::time::timeout(Duration::from_secs(2), async {
            while !b.needs_recovery() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        b.event_task.shutdown().await;
        b.event_task = crate::events::spawn(b.conn.clone(), b.shared.clone(), b.hooks.clone());
        assert!(b.perform(&Action::Click { id: 1 }).await.is_err());
        assert!(b.perform(&Action::Click { id: 1 }).await.is_err());
        let snap = b.snapshot(Mode::Full, 5000).await.unwrap();
        assert!(snap.reset && snap.body.contains("Still here"));
        assert_eq!(b.eval("window.counter").await.unwrap(), 1);
        assert!(!b.shared.lock().unwrap().frame_ranges.contains_key(&1));
        assert!(!b.snapshot(Mode::Full, 5000).await.unwrap().reset);
        b.close().await;
    }

    #[tokio::test]
    async fn restarts_after_process_exit_and_withholds_stale_action() {
        let Some(mut b) = browser().await else { return };
        let old = b.conn.clone();
        let _ = old.call(None, "Browser.close", json!({})).await;
        tokio::time::timeout(Duration::from_secs(5), old.closed()).await.unwrap();
        let err = b.perform(&Action::Navigate { url: "https://example.invalid/".into() }).await.unwrap_err();
        assert!(err.to_string().contains("withheld"), "{err}");
        let snap = b.snapshot(Mode::Full, 5000).await.unwrap();
        assert!(snap.reset && snap.notices[0].contains("No action was replayed"));
        assert_eq!(snap.url, "about:blank");
        assert!(!b.conn.is_closed());
        b.close().await;
    }

    #[tokio::test]
    async fn recovers_renderer_without_reloading_crashed_page() {
        let Some(mut b) = browser().await else { return };
        b.eval("document.title='Crash test'").await.unwrap();
        let sid = b.top().await.unwrap();
        let conn = b.conn.clone();
        let crash = tokio::spawn(async move {
            let _ = conn.call(Some(&sid), "Page.crash", json!({})).await;
        });
        tokio::time::timeout(Duration::from_secs(15), async {
            while !b.needs_recovery() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        crash.abort();
        let snap = b.snapshot(Mode::Full, 5000).await.unwrap();
        assert!(snap.reset && snap.notices[0].contains("crashed"));
        assert_eq!(snap.url, "about:blank");
        b.close().await;
    }
}
