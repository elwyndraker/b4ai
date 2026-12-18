//! Asking a human before a sensitive action.

use std::sync::Arc;
use std::time::Duration;

use crate::policy::Category;

/// What we ask the human about.
#[derive(Clone, Debug)]
pub struct ApprovalRequest {
    /// One sentence for the human, e.g. `click "Place order" on shop.example (payment)`.
    pub summary: String,
    pub site: String,
    pub categories: Vec<Category>,
}

impl ApprovalRequest {
    pub fn question(&self) -> String {
        format!("The AI agent wants to {}. Allow it?", self.summary)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Approved,
    Denied,
    /// No way to reach a human; the policy decides.
    Unavailable,
}

pub use b4ai_core::BoxFuture;

pub trait Approver: Send + Sync {
    fn approve<'a>(&'a self, req: &'a ApprovalRequest) -> BoxFuture<'a, Decision>;
}

/// Approve everything (fully trusted automation only).
pub struct AllowAll;
impl Approver for AllowAll {
    fn approve<'a>(&'a self, _: &'a ApprovalRequest) -> BoxFuture<'a, Decision> {
        Box::pin(async { Decision::Approved })
    }
}

/// Nobody to ask.
pub struct NoHuman;
impl Approver for NoHuman {
    fn approve<'a>(&'a self, _: &'a ApprovalRequest) -> BoxFuture<'a, Decision> {
        Box::pin(async { Decision::Unavailable })
    }
}

/// Run a command to ask; exit code 0 means approved. The question is in
/// `$B4AI_APPROVAL`. Example: `zenity --question --text "$B4AI_APPROVAL"`.
pub struct CommandApprover {
    pub command: String,
    pub timeout: Duration,
}

impl Approver for CommandApprover {
    fn approve<'a>(&'a self, req: &'a ApprovalRequest) -> BoxFuture<'a, Decision> {
        Box::pin(async move {
            let child = tokio::process::Command::new("sh")
                .arg("-c")
                .arg(&self.command)
                .env("B4AI_APPROVAL", req.question())
                .env("B4AI_APPROVAL_SITE", &req.site)
                .stdin(std::process::Stdio::null())
                .kill_on_drop(true)
                .status();
            match tokio::time::timeout(self.timeout, child).await {
                Ok(Ok(status)) if status.success() => Decision::Approved,
                Ok(Ok(_)) | Err(_) => Decision::Denied,
                Ok(Err(_)) => Decision::Unavailable,
            }
        })
    }
}

/// Ask on the controlling terminal (`/dev/tty`), for interactive use.
pub struct TerminalApprover;

impl Approver for TerminalApprover {
    fn approve<'a>(&'a self, req: &'a ApprovalRequest) -> BoxFuture<'a, Decision> {
        let question = req.question();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                use std::io::{BufRead, Write};
                let Ok(tty) = std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty") else {
                    return Decision::Unavailable;
                };
                let mut w = &tty;
                let _ = write!(w, "\n⚠  {question} [y/N] ");
                let _ = w.flush();
                let mut answer = String::new();
                if std::io::BufReader::new(&tty).read_line(&mut answer).is_err() {
                    return Decision::Unavailable;
                }
                if matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
                    Decision::Approved
                } else {
                    Decision::Denied
                }
            })
            .await
            .unwrap_or(Decision::Unavailable)
        })
    }
}

/// Try approvers in order until one can reach a human.
pub struct Chain(pub Vec<Arc<dyn Approver>>);

impl Approver for Chain {
    fn approve<'a>(&'a self, req: &'a ApprovalRequest) -> BoxFuture<'a, Decision> {
        Box::pin(async move {
            for a in &self.0 {
                match a.approve(req).await {
                    Decision::Unavailable => continue,
                    d => return d,
                }
            }
            Decision::Unavailable
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req() -> ApprovalRequest {
        ApprovalRequest {
            summary: "click \"Pay\" on shop.example".into(),
            site: "shop.example".into(),
            categories: vec![],
        }
    }

    #[tokio::test]
    async fn command_exit_code_decides() {
        let yes = CommandApprover { command: "test -n \"$B4AI_APPROVAL\"".into(), timeout: Duration::from_secs(5) };
        assert_eq!(yes.approve(&req()).await, Decision::Approved);
        let no = CommandApprover { command: "exit 1".into(), timeout: Duration::from_secs(5) };
        assert_eq!(no.approve(&req()).await, Decision::Denied);
        let slow = CommandApprover { command: "sleep 5".into(), timeout: Duration::from_millis(100) };
        assert_eq!(slow.approve(&req()).await, Decision::Denied);
    }

    #[tokio::test]
    async fn chain_skips_unavailable() {
        let c = Chain(vec![Arc::new(NoHuman), Arc::new(AllowAll)]);
        assert_eq!(c.approve(&req()).await, Decision::Approved);
        assert_eq!(Chain(vec![Arc::new(NoHuman)]).approve(&req()).await, Decision::Unavailable);
    }
}
