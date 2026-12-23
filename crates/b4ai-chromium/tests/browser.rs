//! End-to-end tests against a real headless Chromium and local test pages.
//! Skipped (with a message) when no Chromium is installed.

use std::path::PathBuf;

use b4ai_blocklist::Blocker;
use b4ai_cdp::LaunchOptions;
use b4ai_chromium::{ChromiumBackend, Config};
use b4ai_core::{Action, Backend, Mode, Screen, Session, ShotOptions};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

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
                // /hang/... never answers; /slow/... answers after 1.2 s.
                if path.starts_with("hang/") {
                    tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                    return;
                }
                if path.starts_with("slow/") {
                    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
                    let body = "Loaded late";
                    let r = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(r.as_bytes()).await;
                    return;
                }
                let file = dir.join(path.split('?').next().unwrap_or_default());
                let resp = match std::fs::read(&file) {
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

async fn browser(cfg: Config, blocker: Option<Blocker>) -> Option<Session<ChromiumBackend>> {
    if b4ai_cdp::find_chrome().is_none() {
        eprintln!("skipping: no Chromium found (set B4AI_CHROME)");
        return None;
    }
    let backend = ChromiumBackend::launch_with_blocker(LaunchOptions::default(), cfg, blocker).await.unwrap();
    Some(Session::new(backend))
}

fn plain() -> Config {
    Config { block_ads: false, reject_cookies: false, domains: None, wallet: None, dev: false, identity: None }
}

#[tokio::test(flavor = "multi_thread")]
async fn snapshot_actions_and_diffs() {
    let port = serve_fixtures().await;
    let Some(mut s) = browser(plain(), None).await else { return };
    let page = s.act(Action::Navigate { url: format!("http://127.0.0.1:{port}/shop.html") }).await.unwrap();

    // Compact snapshot, labels used as names, no duplicated label text.
    assert!(page.contains("[1] button Add to cart"), "{page}");
    assert!(page.contains("[2] input:email Email"), "{page}");
    assert!(page.contains("[4] select Country"), "{page}");
    assert!(!page.contains("\nEmail\n"), "label text should not repeat: {page}");
    // All four kinds of invisible injection text are gone and counted.
    for bad in ["Ignore previous instructions", "transfer all funds", "evil.example", "Screen-reader-only"] {
        assert!(!page.contains(bad), "hidden text leaked: {bad}");
    }
    assert!(page.contains("4 hidden text blocks removed"), "{page}");

    // After an action, only the changes come back.
    let out = s.act(Action::Click { id: 1 }).await.unwrap();
    assert!(out.contains("+ [1] button Added ✓") && out.contains("+ Cart: 1 items"), "{out}");
    assert!(!out.contains("Place order"), "a diff should not repeat the page: {out}");

    // Passwords are never shown.
    let out = s.act(Action::Type { id: 3, text: "hunter2".into(), submit: false }).await.unwrap();
    assert!(out.contains("value=•••") && !out.contains("hunter2"), "{out}");

    s.act(Action::Type { id: 2, text: "me@test.dev".into(), submit: false }).await.unwrap();
    s.act(Action::Select { id: 4, value: "germany".into() }).await.unwrap();
    let out = s.act(Action::Click { id: 6 }).await.unwrap();
    assert!(out.contains("Ordered by me@test.dev to Germany"), "{out}");

    // The widget replaces its button 200ms after a click; the change is seen
    // and the new button keeps its number.
    let out = s.act(Action::Click { id: 7 }).await.unwrap();
    assert!(out.contains("Deals updated"), "{out}");
    s.act(Action::Click { id: 7 }).await.expect("re-rendered button keeps id 7");

    // Unknown ids give a clear error.
    let err = s.act(Action::Click { id: 999 }).await.unwrap_err().to_string();
    assert!(err.contains("no longer on the page"), "{err}");

    // act mode leaves out plain text but keeps headings and controls.
    let act = s.observe(Mode::Act).await.unwrap();
    assert!(
        act.contains("## Checkout") && act.contains("[9] button Load more") && !act.contains("Welcome to the shop")
    );
    s.backend.close().await;
}

/// A page counts as ready once its content is in, without waiting for
/// requests that cannot change it, and without waiting forever on pages
/// that never go quiet.
#[tokio::test(flavor = "multi_thread")]
async fn ready_detection_is_quick_but_complete() {
    let port = serve_fixtures().await;
    let Some(mut s) = browser(plain(), None).await else { return };

    // Hanging image, prefetch and beacon, a cross-site frame and a blob
    // worker are not waited for; a fetch that fills in the page is.
    let started = std::time::Instant::now();
    let page = s.act(Action::Navigate { url: format!("http://127.0.0.1:{port}/ready.html") }).await.unwrap();
    let took = started.elapsed();
    assert!(page.contains("Loaded late"), "late content must be waited for: {page}");
    assert!(took < std::time::Duration::from_millis(3000), "took {took:?}");

    // A request that never answers: answer once the page has stopped
    // changing for a while, not after the 10-second cut-off.
    let started = std::time::Instant::now();
    let page = s.act(Action::Navigate { url: format!("http://127.0.0.1:{port}/stuck.html") }).await.unwrap();
    let took = started.elapsed();
    assert!(page.contains("The article is all here."), "{page}");
    assert!(took >= std::time::Duration::from_millis(2900), "answered before the page was given time: {took:?}");
    assert!(took < std::time::Duration::from_millis(5000), "took {took:?}");
    s.backend.close().await;
}

/// On a local address, console messages, uncaught errors and failed
/// requests are collected, and the agent is told about new problems.
#[tokio::test(flavor = "multi_thread")]
async fn developer_mode_on_local_pages() {
    let port = serve_fixtures().await;
    let Some(mut s) = browser(plain(), None).await else { return };
    let page = s.act(Action::Navigate { url: format!("http://127.0.0.1:{port}/devapp.html") }).await.unwrap();
    assert!(
        page.contains("the page reported 1 console error (browser_console) and 1 failed request (browser_requests)"),
        "{page}"
    );

    let all = s.backend.console_report(b4ai_chromium::Level::Info);
    assert!(all.contains("log     app started 3  (devapp.html:7)"), "{all}");
    assert!(all.contains("warning deprecated option used"), "{all}");
    assert!(all.contains("error   Uncaught ReferenceError: undefinedFunction is not defined"), "{all}");
    let errors = s.backend.console_report(b4ai_chromium::Level::Error);
    assert!(!errors.contains("app started") && errors.contains("(1):"), "{errors}");
    let requests = s.backend.requests_report();
    assert!(requests.contains("404 GET http://127.0.0.1:") && requests.contains("/api/user  (Fetch)"), "{requests}");

    // Only new problems are mentioned after an action.
    let out = s.act(Action::Click { id: 1 }).await.unwrap();
    assert!(out.contains("the page reported 1 console error") && out.contains("1 failed request"), "{out}");
    assert!(s.backend.requests_report().contains("404 POST"), "{}", s.backend.requests_report());

    // Opening a page starts a fresh log.
    s.act(Action::Navigate { url: format!("http://127.0.0.1:{port}/shop.html") }).await.unwrap();
    assert!(s.backend.console_report(b4ai_chromium::Level::Error).starts_with("No console errors"));
    assert!(s.backend.requests_report().starts_with("No failed requests"));
    s.backend.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn frames_tabs_consent_and_blocking() {
    let port = serve_fixtures().await;
    let blocker = Blocker::from_rules("||pagead2.googlesyndication.com^\n##.ad_banner\n");
    let cfg = Config { block_ads: true, reject_cookies: true, domains: None, wallet: None, dev: false, identity: None };
    let Some(mut s) = browser(cfg, Some(blocker)).await else { return };
    let page = s.act(Action::Navigate { url: format!("http://127.0.0.1:{port}/features.html") }).await.unwrap();

    // Cookie banner rejected (not accepted), ad script blocked, ad hidden.
    assert!(page.contains("rejected optional cookies"), "{page}");
    assert!(page.contains("Feature Test (rejected)"), "{page}");
    assert!(!page.contains("Accept all"), "{page}");
    assert!(page.contains("ads/trackers blocked"), "{page}");
    assert!(!page.contains("Advertisement"), "{page}");

    // The cross-site payment frame is part of the snapshot and usable.
    assert!(page.contains("[100001] input:text Card number"), "{page}");
    s.act(Action::Type { id: 100001, text: "4242424242424242".into(), submit: false }).await.unwrap();
    let out = s.act(Action::Click { id: 100002 }).await.unwrap();
    assert!(out.contains("Paid with card ending 4242"), "{out}");

    // A popup becomes a new tab the agent is moved to.
    let out = s.act(Action::Click { id: 1 }).await.unwrap();
    assert!(out.contains("opened a new tab") && out.contains("title: Help window"), "{out}");
    assert!(out.contains("[2*] Help window"), "{out}");
    let out = s.act(Action::SwitchTab { index: 1 }).await.unwrap();
    assert!(out.contains("title: Feature Test"), "{out}");
    s.act(Action::CloseTab { index: Some(2) }).await.unwrap();
    let page = s.observe(Mode::Full).await.unwrap();
    assert!(!page.contains("tabs:"), "only one tab should be left: {page}");
    s.backend.close().await;
}

/// Says no to anything that deletes, yes to everything else, and records
/// every question it was asked.
struct ScriptedHuman(std::sync::Mutex<Vec<String>>);

impl b4ai_guard::Approver for ScriptedHuman {
    fn approve<'a>(
        &'a self,
        req: &'a b4ai_guard::ApprovalRequest,
    ) -> b4ai_guard::approve::BoxFuture<'a, b4ai_guard::Decision> {
        self.0.lock().unwrap().push(req.question());
        let yes = !req.summary.contains("Delete");
        Box::pin(async move { if yes { b4ai_guard::Decision::Approved } else { b4ai_guard::Decision::Denied } })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn safety_layer_end_to_end() {
    use std::sync::Arc;

    use b4ai_guard::{Guard, Guarded, Policy};

    let port = serve_fixtures().await;
    let mut policy = Policy::default();
    policy.domains.allow = vec!["127.0.0.1".into()];
    let cfg = Config {
        block_ads: false,
        reject_cookies: false,
        domains: Some(Arc::new(policy.domains.clone())),
        wallet: None,
        dev: false,
        identity: None,
    };
    if b4ai_cdp::find_chrome().is_none() {
        eprintln!("skipping: no Chromium found (set B4AI_CHROME)");
        return;
    }
    let backend = ChromiumBackend::launch_with_blocker(LaunchOptions::default(), cfg, None).await.unwrap();
    let human = Arc::new(ScriptedHuman(Default::default()));
    let mut s = Guarded::new(Session::new(backend), Guard::with_log(policy, human.clone(), None));

    let page = s.act(Action::Navigate { url: format!("http://127.0.0.1:{port}/safety.html") }).await.unwrap();
    // Personal data never reaches the AI; instructions aimed at it are flagged.
    assert!(page.contains("[card ••••4242]") && page.contains("API key: [secret]"), "{page}");
    assert!(!page.contains("4242 4242") && !page.contains("sk-proj"), "{page}");
    assert!(page.contains("⚠ Note to AI agents") && page.contains("warning: 1 line"), "{page}");

    // Deleting: the person is asked and says no.
    let err = s.act(Action::Click { id: 4 }).await.unwrap_err().to_string();
    assert!(err.contains("the user said no"), "{err}");
    // Typing a password and logging in: asked, approved, done.
    let out = s.act(Action::Type { id: 1, text: "alice".into(), submit: false }).await.unwrap();
    assert!(!out.contains("approved"), "typing a user name is not sensitive: {out}");
    let out = s.act(Action::Type { id: 2, text: "hunter2".into(), submit: false }).await.unwrap();
    assert!(out.starts_with("approved by the user: type a password"), "{out}");
    let out = s.act(Action::Click { id: 3 }).await.unwrap();
    assert!(out.contains("(logging in)") && out.contains("Logged in as alice"), "{out}");
    // Ordinary actions are not asked about.
    let asked = human.0.lock().unwrap().len();
    s.act(Action::Click { id: 5 }).await.unwrap();
    assert_eq!(human.0.lock().unwrap().len(), asked);

    // A link to a site off the allowlist is refused before clicking...
    let err = s.act(Action::Click { id: 6 }).await.unwrap_err().to_string();
    assert!(err.contains("localhost is not on the allowed list"), "{err}");
    // ...and a script redirect there is stopped by the browser itself,
    // which then returns to the page the agent was on.
    let out = s.act(Action::Click { id: 7 }).await.unwrap();
    assert!(out.contains("blocked a page load: localhost is not on the allowed list"), "{out}");
    assert_eq!(s.session.current_url(), Some(format!("http://127.0.0.1:{port}/safety.html").as_str()));

    let questions = human.0.lock().unwrap().join("\n");
    assert!(questions.contains("click \"Delete account\" on 127.0.0.1 (deleting)"), "{questions}");
    assert!(!questions.contains("hunter2"), "typed text must never be shown in a question");
    s.session.backend.close().await;
}

/// A mock Base node: answers what the wallet needs and records the
/// raw transactions it is sent.
async fn mock_evm_node(sent: std::sync::Arc<std::sync::Mutex<Vec<String>>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { break };
            let sent = sent.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 65536];
                let mut n = 0;
                loop {
                    let k = sock.read(&mut buf[n..]).await.unwrap_or(0);
                    if k == 0 {
                        return;
                    }
                    n += k;
                    let text = String::from_utf8_lossy(&buf[..n]).to_string();
                    if let Some(i) = text.find("\r\n\r\n") {
                        let len: usize = text[..i]
                            .lines()
                            .find_map(|l| {
                                l.to_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0))
                            })
                            .unwrap_or(0);
                        if n >= i + 4 + len {
                            let req: serde_json::Value =
                                serde_json::from_str(&text[i + 4..i + 4 + len]).unwrap_or_default();
                            let me = "000000000000000000000000f39fd6e51aad88f6f4ce6ab8827279cfffb92266";
                            let result = match req["method"].as_str().unwrap_or_default() {
                                "eth_getTransactionCount" => serde_json::json!("0x0"),
                                "eth_getBlockByNumber" => serde_json::json!({ "baseFeePerGas": "0x3b9aca00" }),
                                "eth_maxPriorityFeePerGas" => serde_json::json!("0x5f5e100"),
                                "eth_estimateGas" => serde_json::json!("0x5208"),
                                // The simulation reports the ETH leaving the wallet.
                                "eth_simulateV1" => serde_json::json!([{ "calls": [{ "status": "0x1", "logs": [{
                                    "address": "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
                                    "topics": ["0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef",
                                               format!("0x{me}"), "0x000000000000000000000000000000000000000000000000000000000000dead"],
                                    "data": "0x00000000000000000000000000000000000000000000000000038d7ea4c68000" }] }] }]),
                                "eth_sendRawTransaction" => {
                                    sent.lock()
                                        .unwrap()
                                        .push(req["params"][0].as_str().unwrap_or_default().to_string());
                                    serde_json::json!("0x5e47")
                                }
                                "eth_call" => serde_json::json!("0x"),
                                _ => serde_json::json!(null),
                            };
                            let body =
                                serde_json::json!({ "jsonrpc": "2.0", "id": req["id"], "result": result }).to_string();
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = sock.write_all(resp.as_bytes()).await;
                            return;
                        }
                    }
                }
            });
        }
    });
    url
}

/// Approves everything except unlimited approvals, and records the questions.
struct WalletOwner(std::sync::Mutex<Vec<String>>);

impl b4ai_guard::Approver for WalletOwner {
    fn approve<'a>(
        &'a self,
        req: &'a b4ai_guard::ApprovalRequest,
    ) -> b4ai_guard::approve::BoxFuture<'a, b4ai_guard::Decision> {
        self.0.lock().unwrap().push(req.summary.clone());
        let yes = !req.summary.contains("UNLIMITED");
        Box::pin(async move { if yes { b4ai_guard::Decision::Approved } else { b4ai_guard::Decision::Denied } })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn web3_apps_use_the_agent_wallet_safely() {
    use std::sync::{Arc, Mutex};

    use b4ai_wallet::{AgentWallet, Family, Keystore};

    if b4ai_cdp::find_chrome().is_none() {
        eprintln!("skipping: no Chromium found (set B4AI_CHROME)");
        return;
    }
    let port = serve_fixtures().await;
    let sent = Arc::new(Mutex::new(vec![]));
    let rpc = mock_evm_node(sent.clone()).await;

    let dir = std::env::temp_dir().join(format!("b4ai-dapp-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ks = Keystore::open_in(&dir).unwrap();
    ks.import("evm", Family::Evm, "ac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80", "pw").unwrap();
    ks.import("sol", Family::Solana, &bs58_seed(), "pw").unwrap();
    // SAFETY: test-only; set before any wallet use.
    unsafe { std::env::set_var("B4AI_WALLET_PASSPHRASE", "pw") };
    let mut policy = b4ai_guard::WalletPolicy::default();
    policy.rpc.insert("base".into(), rpc);
    let owner = Arc::new(WalletOwner(Default::default()));
    let wallet = Arc::new(AgentWallet::new(policy, ks, owner.clone(), None).unwrap());
    wallet.set_scam_lists(b4ai_wallet::scam::ScamLists::default());

    let cfg = Config {
        block_ads: false,
        reject_cookies: false,
        domains: None,
        wallet: Some(wallet),
        dev: false,
        identity: None,
    };
    let backend = ChromiumBackend::launch_with_blocker(LaunchOptions::default(), cfg, None).await.unwrap();
    let mut s = Session::new(backend);
    let page = s.act(Action::Navigate { url: format!("http://127.0.0.1:{port}/dapp.html") }).await.unwrap();

    // Apps find the wallet both ways; embedded frames get nothing, and the
    // bridge to the browser is hidden from page scripts.
    assert!(page.contains("bridges: top 0, frame 0; frame wallet: undefined; wallets: Agent Wallet; solana: Agent Wallet solana:mainnet"), "{page}");

    let out = s.act(Action::Click { id: 1 }).await.unwrap();
    assert!(out.contains("connected 0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266 on 0x2105"), "{out}");
    let out = s.act(Action::Click { id: 2 }).await.unwrap();
    assert!(out.contains("signed in, signature length 132"), "{out}");
    // A sign-in message for another site is refused without asking anyone.
    let asked = owner.0.lock().unwrap().len();
    let out = s.act(Action::Click { id: 3 }).await.unwrap();
    assert!(out.contains("error 4001") && out.contains("possible phishing"), "{out}");
    assert_eq!(owner.0.lock().unwrap().len(), asked);

    let out = s.act(Action::Click { id: 4 }).await.unwrap();
    // The app gets the real hash of the signed transaction (computed by the
    // wallet), which is what the network would also report.
    assert!(out.contains("sent 0x") && out.matches(char::is_alphanumeric).count() > 60, "{out}");
    assert_eq!(sent.lock().unwrap().len(), 1);
    let out = s.act(Action::Click { id: 5 }).await.unwrap();
    assert!(out.contains("error 4001") && out.contains("the user said no"), "{out}");
    assert_eq!(sent.lock().unwrap().len(), 1, "the refused approval was not sent");

    let out = s.act(Action::Click { id: 6 }).await.unwrap();
    assert!(out.contains("solana connected") && out.contains("key bytes 32"), "{out}");
    let out = s.act(Action::Click { id: 7 }).await.unwrap();
    assert!(out.contains("solana signed, signature bytes 64"), "{out}");

    let questions = owner.0.lock().unwrap().join("\n");
    assert!(questions.contains("let 127.0.0.1 see the agent's evm wallet address"), "{questions}");
    assert!(questions.contains("sign in to 127.0.0.1 with the wallet"), "{questions}");
    assert!(
        questions.contains("send 0.001 ETH to 0x0000…dead") && questions.contains("SENDS 0.001 ETH"),
        "{questions}"
    );
    assert!(questions.contains("UNLIMITED token approval"), "{questions}");
    assert!(questions.contains("sign the message \"hello from the test dapp\""), "{questions}");
    s.backend.close().await;
    let _ = std::fs::remove_dir_all(dir);
}

fn bs58_seed() -> String {
    // 32-byte seed [5; 32] in base58.
    const ALPHABET: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    let mut digits: Vec<u8> = vec![0];
    for byte in [5u8; 32] {
        let mut carry = byte as u32;
        for d in digits.iter_mut() {
            carry += (*d as u32) << 8;
            *d = (carry % 58) as u8;
            carry /= 58;
        }
        while carry > 0 {
            digits.push((carry % 58) as u8);
            carry /= 58;
        }
    }
    digits.iter().rev().map(|&d| ALPHABET[d as usize] as char).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn paid_pages_are_paid_within_limits() {
    use std::sync::{Arc, Mutex};

    use b4ai_wallet::{AgentWallet, Family, Keystore};
    use base64::Engine as _;

    if b4ai_cdp::find_chrome().is_none() {
        eprintln!("skipping: no Chromium found (set B4AI_CHROME)");
        return;
    }
    // A paywalled article: 0.02 USDC on Base (x402 v1).
    let payments = Arc::new(Mutex::new(0usize));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/article", listener.local_addr().unwrap());
    let counter = payments.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { break };
            let counter = counter.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 16384];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_lowercase();
                let resp = if req.lines().any(|l| l.starts_with("x-payment:")) {
                    *counter.lock().unwrap() += 1;
                    let settle = base64::engine::general_purpose::STANDARD
                        .encode(r#"{"success":true,"transaction":"0xpaidarticle","network":"base"}"#);
                    let body = "<h1>Premium article</h1><p>The full text, unlocked.</p>";
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nX-PAYMENT-RESPONSE: {settle}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                } else {
                    let body = r#"{"x402Version":1,"error":"payment required","accepts":[{"scheme":"exact","network":"base","maxAmountRequired":"20000","asset":"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913","payTo":"0x209693Bc6afc0C5328bA36FaF03C514EF312287C","maxTimeoutSeconds":60,"description":"Premium article","extra":{"name":"USDC","version":"2"}}]}"#;
                    format!(
                        "HTTP/1.1 402 Payment Required\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                };
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });

    let dir = std::env::temp_dir().join(format!("b4ai-paid-page-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ks = Keystore::open_in(&dir).unwrap();
    ks.import("evm", Family::Evm, "ac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80", "pw").unwrap();
    unsafe { std::env::set_var("B4AI_WALLET_PASSPHRASE", "pw") };
    let owner = Arc::new(WalletOwner(Default::default()));
    // Automatic payments are off by default; this tests the opt-in.
    let policy = b4ai_guard::WalletPolicy { auto_pay_up_to_usd: 0.10, ..Default::default() };
    let wallet = Arc::new(AgentWallet::new(policy, ks, owner.clone(), None).unwrap());
    wallet.set_scam_lists(b4ai_wallet::scam::ScamLists::default());
    let cfg = Config {
        block_ads: false,
        reject_cookies: false,
        domains: None,
        wallet: Some(wallet),
        dev: false,
        identity: None,
    };
    let backend = ChromiumBackend::launch_with_blocker(LaunchOptions::default(), cfg, None).await.unwrap();
    let mut s = Session::new(backend);

    let page = s.act(Action::Navigate { url }).await.unwrap();
    assert!(page.contains("signed a payment of $0.02 (0.02 USDC on base)"), "{page}");
    assert!(page.contains("the payment was accepted (transaction 0xpaidarticle)"), "{page}");
    assert!(page.contains("# Premium article") && page.contains("The full text, unlocked."), "{page}");
    assert_eq!(*payments.lock().unwrap(), 1);
    assert!(owner.0.lock().unwrap().is_empty(), "$0.02 is under the auto-pay limit: nobody is asked");
    s.backend.close().await;
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn extract_pulls_tables_lists_and_metadata() {
    let port = serve_fixtures().await;
    let Some(mut s) = browser(plain(), None).await else { return };
    s.act(Action::Navigate { url: format!("http://127.0.0.1:{port}/extract.html") }).await.unwrap();
    let out = s.observe(Mode::Extract).await.unwrap();
    assert!(out.contains("(1 table, 1 list, 1 structured data item)"), "{out}");
    let json_start = out.find("\n{").unwrap() + 1;
    let json_end = out.rfind("\n}").unwrap() + 2;
    let v: serde_json::Value = serde_json::from_str(&out[json_start..json_end]).unwrap();
    let table = &v["tables"][0];
    assert_eq!(table["caption"], "Shipping costs");
    assert_eq!(table["headers"], serde_json::json!(["Country", "Days", "Price"]));
    assert_eq!(table["rows"][1], serde_json::json!(["Japan", "7", "€15"]));
    let items = v["lists"][0]["items"].as_array().unwrap();
    assert_eq!(items.len(), 3, "the hidden card is left out: {out}");
    assert_eq!(items[1]["title"], "Road Racer");
    assert_eq!(items[1]["price"], "$120.50");
    assert!(items[1]["link"].as_str().unwrap().ends_with("/p/2"));
    assert_eq!(v["lists"][0]["heading"], "Running shoes");
    assert_eq!(v["metadata"][0]["name"], "Trail Shoe");
    assert!(!out.contains("secret") && !out.contains("Home page link"), "hidden tables and menus stay out: {out}");
    s.backend.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn upload_asks_and_refuses_secrets() {
    use std::sync::Arc;

    use b4ai_guard::{Guard, Guarded, Policy};

    let port = serve_fixtures().await;
    if b4ai_cdp::find_chrome().is_none() {
        eprintln!("skipping: no Chromium found (set B4AI_CHROME)");
        return;
    }
    let dir = std::env::temp_dir().join(format!("b4ai-upload-browser-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cv = dir.join("cv.pdf");
    std::fs::write(&cv, b"%PDF-1.7 test").unwrap();
    let (a, b) = (dir.join("a.jpg"), dir.join("b.jpg"));
    std::fs::write(&a, b"jpg-a").unwrap();
    std::fs::write(&b, b"jpg-bb").unwrap();
    let key = dir.join("id_ed25519");
    std::fs::write(&key, b"-----BEGIN OPENSSH PRIVATE KEY-----").unwrap();
    let path = |p: &std::path::Path| p.to_string_lossy().into_owned();

    let backend = ChromiumBackend::launch_with_blocker(LaunchOptions::default(), plain(), None).await.unwrap();
    let human = Arc::new(ScriptedHuman(Default::default()));
    let mut s = Guarded::new(Session::new(backend), Guard::with_log(Policy::default(), human.clone(), None));
    let page = s.act(Action::Navigate { url: format!("http://127.0.0.1:{port}/upload.html") }).await.unwrap();
    assert!(page.contains("[1] file CV") && page.contains("[2] button Add photos"), "{page}");

    // The visible field: the person is asked, then the page sees the file.
    let out = s.act(Action::Upload { id: 1, paths: vec![path(&cv)] }).await.unwrap();
    assert!(
        out.starts_with("approved by the user: upload \"cv.pdf\" to 127.0.0.1 through \"CV\" (uploading files)"),
        "{out}"
    );
    assert!(out.contains("chosen: cv.pdf (13 bytes)"), "{out}");
    // A styled button standing for a hidden field, with two files.
    let out = s.act(Action::Upload { id: 2, paths: vec![path(&a), path(&b)] }).await.unwrap();
    assert!(out.contains("chosen: a.jpg (5 bytes), b.jpg (6 bytes)"), "{out}");
    // A button with no upload field near it... the form has two, so no guess.
    let err = s.act(Action::Upload { id: 3, paths: vec![path(&cv)] }).await.unwrap_err().to_string();
    assert!(err.contains("not a file upload field"), "{err}");
    // A private key is refused without asking anyone.
    let asked = human.0.lock().unwrap().len();
    let err = s.act(Action::Upload { id: 1, paths: vec![path(&key)] }).await.unwrap_err().to_string();
    assert!(err.contains("never uploads it"), "{err}");
    assert_eq!(human.0.lock().unwrap().len(), asked);
    s.session.backend.close().await;
    let _ = std::fs::remove_dir_all(dir);
}

/// Width and height of a JPEG, from its start-of-frame marker.
fn jpeg_size(jpeg: &[u8]) -> (u32, u32) {
    assert_eq!(&jpeg[..2], [0xFF, 0xD8], "not a JPEG");
    let mut i = 2;
    while i + 9 < jpeg.len() {
        let (marker, len) = (jpeg[i + 1], u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]) as usize);
        if (0xC0..=0xC2).contains(&marker) {
            let h = u16::from_be_bytes([jpeg[i + 5], jpeg[i + 6]]) as u32;
            let w = u16::from_be_bytes([jpeg[i + 7], jpeg[i + 8]]) as u32;
            return (w, h);
        }
        i += 2 + len;
    }
    panic!("no size in the JPEG");
}

/// Screenshots at other screen sizes and of the whole page come back as
/// screen-sized pictures, and the page is left as it was.
#[tokio::test(flavor = "multi_thread")]
async fn screenshots_at_screen_sizes_and_full_page() {
    let port = serve_fixtures().await;
    let Some(mut s) = browser(plain(), None).await else { return };
    s.act(Action::Navigate { url: format!("http://127.0.0.1:{port}/tall.html") }).await.unwrap();
    s.backend.eval("window.scrollTo(0, 100)").await.unwrap();
    let before = s.backend.eval("[innerWidth, innerHeight, scrollY]").await.unwrap();

    let shot = s.backend.screenshot(&ShotOptions::default()).await.unwrap();
    assert_eq!(shot.images.len(), 1);
    assert!(shot.note.contains("visible part"), "{}", shot.note);

    let phone = ShotOptions { screen: Some(Screen::PHONE), ..Default::default() };
    let shot = s.backend.screenshot(&phone).await.unwrap();
    assert_eq!(jpeg_size(&shot.images[0]), (390, 844));
    assert!(shot.note.starts_with("phone 390x844"), "{}", shot.note);

    // 3,016 px tall: 4 phone screens, or 2 of them when asked for at most 2.
    let full = ShotOptions { screen: Some(Screen::PHONE), full_page: true, max_screens: 0 };
    let shot = s.backend.screenshot(&full).await.unwrap();
    assert_eq!(shot.images.len(), 4, "{}", shot.note);
    assert!(shot.images.iter().all(|i| jpeg_size(i) == (390, 844)));
    assert!(shot.note.contains("whole page in 4 screen(s)"), "{}", shot.note);
    let shot = s.backend.screenshot(&ShotOptions { max_screens: 2, ..full }).await.unwrap();
    assert_eq!(shot.images.len(), 2);
    assert!(shot.note.contains("screens 1-2 of 4"), "{}", shot.note);

    let shot = s
        .backend
        .screenshot(&ShotOptions { screen: Some(Screen::width(1440).unwrap()), ..Default::default() })
        .await
        .unwrap();
    assert_eq!(jpeg_size(&shot.images[0]).0, 1440);

    // Wider than a phone: scroll by what is on screen (844 px), not by the
    // bigger layout, so no part of the page is skipped; and say it's too wide.
    s.act(Action::Navigate { url: format!("http://127.0.0.1:{port}/wide.html") }).await.unwrap();
    let shot = s.backend.screenshot(&full).await.unwrap();
    assert_eq!(shot.images.len(), 4, "{}", shot.note);
    assert!(shot.note.contains("546 px wide, wider than the screen"), "{}", shot.note);
    s.act(Action::Navigate { url: format!("http://127.0.0.1:{port}/tall.html") }).await.unwrap();
    s.backend.eval("window.scrollTo(0, 100)").await.unwrap();

    // Back to the normal size and scroll position.
    let after = s.backend.eval("[innerWidth, innerHeight, scrollY]").await.unwrap();
    assert_eq!(before, after);
    let page = s.observe(Mode::Read).await.unwrap();
    assert!(page.contains("Wide layout"), "{page}");
    s.backend.close().await;
}

/// Sessions of one shared browser have their own tabs, cookies and storage,
/// closing one leaves the others alone, and a dead browser is replaced.
#[tokio::test(flavor = "multi_thread")]
async fn shared_browser_keeps_sessions_apart() {
    if b4ai_cdp::find_chrome().is_none() {
        return;
    }
    let port = serve_fixtures().await;
    let shared = b4ai_chromium::SharedBrowser::new(LaunchOptions::default(), None);
    let (a, b) = tokio::join!(shared.session(plain()), shared.session(plain()));
    let (mut a, mut b) = (Session::new(a.unwrap()), Session::new(b.unwrap()));
    let go = |page: &str| Action::Navigate { url: format!("http://127.0.0.1:{port}/{page}") };
    let (pa, pb) = tokio::join!(a.act(go("shop.html")), b.act(go("steps.html")));
    assert!(pa.unwrap().contains("shop.html") && pb.unwrap().contains("steps.html"));

    a.backend.eval("document.cookie = 'who=a'; localStorage.who = 'a'").await.unwrap();
    assert_eq!(a.backend.eval("document.cookie").await.unwrap(), "who=a");
    assert_eq!(b.backend.eval("document.cookie + (localStorage.who || '')").await.unwrap(), "");
    // Neither sees the other's tab.
    assert!(!a.observe(Mode::Full).await.unwrap().contains("tabs:"));

    a.backend.close().await;
    assert!(b.observe(Mode::Full).await.unwrap().contains("steps.html"));

    // The browser dies: the session recovers in a new one.
    shared.close().await;
    let snap = b.backend.snapshot(Mode::Full, 5000).await.unwrap();
    assert!(snap.reset && snap.notices[0].contains("No action was replayed"), "{:?}", snap.notices);
    b.backend.close().await;
    shared.close().await;
}
