//! Logging in with saved logins, in a real headless Chromium against local
//! test pages. Skipped (with a message) when no Chromium is installed.

use std::path::PathBuf;
use std::sync::Arc;

use b4ai_cdp::LaunchOptions;
use b4ai_chromium::{ChromiumBackend, Config};
use b4ai_core::{Action, Mode, Session};
use b4ai_guard::{AllowAll, Approver, Guard, Guarded, NoHuman, Policy};
use b4ai_vault::{Login, NewKey, Unlocked, Vault};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use zeroize::Zeroizing;

const RFC_KEY: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";

/// Serve tests/fixtures over HTTP on 127.0.0.1; returns the port.
async fn serve_fixtures() -> u16 {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { break };
            let dir = dir.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req.split_whitespace().nth(1).unwrap_or("/").trim_start_matches('/').to_string();
                let resp = match std::fs::read(dir.join(path.split('?').next().unwrap_or_default())) {
                    Ok(body) if !path.contains("..") => {
                        let mut r = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        )
                        .into_bytes();
                        r.extend(body);
                        r
                    }
                    _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                };
                let _ = sock.write_all(&resp).await;
            });
        }
    });
    port
}

async fn browser(policy: Policy, approver: impl Approver + 'static) -> Option<Guarded<ChromiumBackend>> {
    if b4ai_cdp::find_chrome().is_none() {
        eprintln!("skipping: no Chromium found (set B4AI_CHROME)");
        return None;
    }
    let cfg =
        Config { block_ads: false, reject_cookies: false, domains: None, wallet: None, dev: false, identity: None };
    let backend = ChromiumBackend::launch(LaunchOptions::default(), cfg).await.unwrap();
    Some(Guarded::new(Session::new(backend), Guard::with_log(policy, Arc::new(approver), None)))
}

fn vault(dir: &tempfile::TempDir, logins: Vec<Login>) -> Unlocked {
    let mut v =
        Vault::open_in(dir.path()).create(NewKey::Passphrase(Zeroizing::new("test passphrase".into()))).unwrap();
    for l in logins {
        v.add(l);
    }
    v
}

#[tokio::test(flavor = "multi_thread")]
async fn fills_a_saved_login_without_showing_the_password() {
    let port = serve_fixtures().await;
    let Some(mut g) = browser(Policy::default(), AllowAll).await else { return };
    let dir = tempfile::tempdir().unwrap();
    let page = format!("http://127.0.0.1:{port}/login.html");

    // Nothing saved for this site: say so, and name the sites that are saved.
    let other = vault(&dir, vec![Login::new("example.com", "ada", "hunter22", None).unwrap()]);
    g.act(Action::Navigate { url: page.clone() }).await.unwrap();
    let err = b4ai_vault::log_in(&mut g, &other).await.unwrap_err().to_string();
    assert!(err.contains("no saved login for 127.0.0.1") && err.contains("example.com"), "{err}");

    // A wrong saved password: the site asks again, and the agent is told.
    let dir2 = tempfile::tempdir().unwrap();
    let wrong = vault(&dir2, vec![Login::new("127.0.0.1", "ada", "not-it-42", None).unwrap()]);
    let out = b4ai_vault::log_in(&mut g, &wrong).await.unwrap();
    assert!(out.contains("still asks for the password"), "{out}");
    assert!(!out.contains("not-it-42"));

    // The right one.
    let dir3 = tempfile::tempdir().unwrap();
    let right = vault(&dir3, vec![Login::new("127.0.0.1", "ada", "hunter22", None).unwrap()]);
    g.act(Action::Navigate { url: page }).await.unwrap();
    let out = b4ai_vault::log_in(&mut g, &right).await.unwrap();
    assert!(out.starts_with("approved by the user: log in to 127.0.0.1 as ada"), "{out}");
    assert!(out.contains("logged in to 127.0.0.1 as ada"), "{out}");
    assert!(out.contains("Welcome, ada"), "{out}");
    assert!(!out.contains("hunter22"), "the password never reaches the agent: {out}");
    let page_now = g.observe(Mode::Full).await.unwrap();
    assert!(!page_now.contains("hunter22"));
    g.session.backend.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn email_then_password_then_one_time_code() {
    let port = serve_fixtures().await;
    let Some(mut g) = browser(Policy::default(), AllowAll).await else { return };
    let dir = tempfile::tempdir().unwrap();
    let page = format!("http://127.0.0.1:{port}/login-steps.html");

    // Without a saved two-step key, the agent is told to ask for the code.
    let no_code = vault(&dir, vec![Login::new("127.0.0.1", "ada@example.com", "hunter22", None).unwrap()]);
    g.act(Action::Navigate { url: page.clone() }).await.unwrap();
    let out = b4ai_vault::log_in(&mut g, &no_code).await.unwrap();
    assert!(out.contains("asks for a one-time code and none is saved"), "{out}");

    let dir2 = tempfile::tempdir().unwrap();
    let with_code = vault(&dir2, vec![Login::new("127.0.0.1", "ada@example.com", "hunter22", Some(RFC_KEY)).unwrap()]);
    g.act(Action::Navigate { url: page }).await.unwrap();
    let out = b4ai_vault::log_in(&mut g, &with_code).await.unwrap();
    assert!(out.contains("logged in to 127.0.0.1 as ada@example.com"), "{out}");
    assert!(out.contains("Signed in as ada@example.com"), "{out}");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let fresh: Vec<String> = [now, now - 30].iter().map(|t| b4ai_vault::totp::code(RFC_KEY, *t).unwrap()).collect();
    assert!(fresh.iter().any(|c| out.contains(&format!("code {c}"))), "typed a current code: {out}");
    g.session.backend.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_person_and_the_policy_decide() {
    let port = serve_fixtures().await;
    let page = format!("http://127.0.0.1:{port}/login.html");
    let dir = tempfile::tempdir().unwrap();
    let saved = vault(&dir, vec![Login::new("127.0.0.1", "ada", "hunter22", None).unwrap()]);

    // Nobody to ask: refused, and nothing is typed.
    let Some(mut g) = browser(Policy::default(), NoHuman).await else { return };
    g.act(Action::Navigate { url: page.clone() }).await.unwrap();
    let err = b4ai_vault::log_in(&mut g, &saved).await.unwrap_err().to_string();
    assert!(err.contains("needs a person's approval (logging in)"), "{err}");
    assert!(!g.observe(Mode::Full).await.unwrap().contains("value=\"ada\""), "nothing was filled in");
    g.session.backend.close().await;

    // This agent may only use other logins.
    let mut policy = Policy::default();
    policy.logins.allow = vec!["github.com".into()];
    let Some(mut g) = browser(policy, AllowAll).await else { return };
    g.act(Action::Navigate { url: page }).await.unwrap();
    let err = b4ai_vault::log_in(&mut g, &saved).await.unwrap_err().to_string();
    assert!(err.contains("hasn't let this agent use the saved login for 127.0.0.1"), "{err}");
    g.session.backend.close().await;

    // A page with no sign-in form.
    let Some(mut g) = browser(Policy::default(), AllowAll).await else { return };
    g.act(Action::Navigate { url: format!("http://127.0.0.1:{port}/tall.html") }).await.unwrap();
    let err = b4ai_vault::log_in(&mut g, &saved).await.unwrap_err().to_string();
    assert!(err.contains("there is no sign-in form on this page"), "{err}");
    g.session.backend.close().await;
}
