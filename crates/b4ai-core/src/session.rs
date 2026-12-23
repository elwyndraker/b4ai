use anyhow::Result;

use crate::{Action, Backend, Mode, Snapshot, diff_snapshots};

/// Default size limit for one snapshot body (about 6k tokens).
pub const DEFAULT_MAX_CHARS: usize = 24_000;

/// One agent's browsing session. Remembers the last snapshot so that after
/// each action only the changes are sent.
pub struct Session<B: Backend> {
    pub backend: B,
    pub max_chars: usize,
    last: Option<Snapshot>,
    mode: Mode,
    last_mode: Mode,
}

impl<B: Backend> Session<B> {
    pub fn new(backend: B) -> Self {
        Self { backend, max_chars: DEFAULT_MAX_CHARS, last: None, mode: Mode::Full, last_mode: Mode::Full }
    }

    /// Preferred representation for subsequent action reports.
    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
    }
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// URL of the page as of the last snapshot.
    pub fn current_url(&self) -> Option<&str> {
        self.last.as_ref().map(|s| s.url.as_str())
    }

    /// A full snapshot in the given mode. Resets the diff baseline when the
    /// mode is `Full`.
    pub async fn observe(&mut self, mode: Mode) -> Result<String> {
        let snap = self.backend.snapshot(mode, self.max_chars).await?;
        let out = snap.render();
        if mode == Mode::Full || mode == self.mode {
            self.last_mode = mode;
            self.last = Some(snap);
        }
        Ok(out)
    }

    /// Perform an action, then report the result: the full page after a
    /// navigation, otherwise only what changed.
    pub async fn act(&mut self, action: Action) -> Result<String> {
        self.backend.perform(&action).await?;
        self.report(&action.describe()).await
    }

    /// After something was done to the page (by `act`, or by several steps
    /// done straight on the backend): `what`, then what changed.
    pub async fn report(&mut self, what: &str) -> Result<String> {
        let snap = self.backend.snapshot(self.mode, self.max_chars).await?;
        let body = match &self.last {
            Some(prev)
                if self.last_mode == self.mode
                    && snap.summary.is_none()
                    && prev.summary.is_none()
                    && !snap.reset
                    && prev.url == snap.url =>
            {
                diff_snapshots(prev, &snap).unwrap_or_else(|| snap.render())
            }
            _ => snap.render(),
        };
        self.last_mode = self.mode;
        self.last = Some(snap);
        Ok(format!("{what}\n{body}"))
    }
}
