//! Signed identity in a real headless Chromium: every request carries a
//! signature for its own host, and adding the headers doesn't break
//! cross-site requests. Skipped (with a message) when no Chromium is
//! installed.

use std::sync::{Arc, Mutex};

use b4ai_cdp::LaunchOptions;
use b4ai_chromium::{ChromiumBackend, Config};
use b4ai_core::{Action, Mode, Session};
use b4ai_vault::identity::{Identity, NewKeyPlace};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD as B64, URL_SAFE_NO_PAD as B64URL};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

type Seen = Arc<Mutex<Vec<(u16, String, Vec<(String, String)>)>>>;

/// A server that answers `body` to everything and records each request's
/// port, path and headers.
async fn serve(seen: Seen, body: impl Fn(u16) -> String + Send + Sync + 'static) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let body = Arc::new(body);
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { break };
            let (seen, body) = (seen.clone(), body.clone());
            tokio::spawn(async move {
                let mut buf = vec![0u8; 16384];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let mut lines = req.lines();
                let path = lines.next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("/").to_string();
                let headers = lines
                    .take_while(|l| !l.is_empty())
                    .filter_map(|l| l.split_once(':'))
                    .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
                    .collect();
                seen.lock().unwrap().push((port, path, headers));
                let b = body(port);
                let r = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
                    b.len()
                );
                let _ = sock.write_all(r.as_bytes()).await;
            });
        }
    });
    port
}

#[tokio::test(flavor = "multi_thread")]
async fn every_request_is_signed_for_its_own_host() {
    if b4ai_cdp::find_chrome().is_none() {
        eprintln!("skipping: no Chromium found (set B4AI_CHROME)");
        return;
    }
    let seen: Seen = Arc::default();
    let api = serve(seen.clone(), |_| "api ok".to_string()).await;
    let page = serve(seen.clone(), move |_| {
        format!(
            "<html><body><p id=out>waiting</p><script>
               fetch('http://127.0.0.1:{api}/data').then(r => r.text())
                 .then(t => document.getElementById('out').textContent = 'cross-site said: ' + t)
                 .catch(e => document.getElementById('out').textContent = 'failed: ' + e);
             </script></body></html>"
        )
    })
    .await;

    let dir = tempfile::tempdir().unwrap();
    let signer = Identity::open_in(dir.path()).create("https://bots.example.com", NewKeyPlace::File).unwrap();
    let x = B64URL.decode(signer.jwk()["x"].as_str().unwrap()).unwrap();
    let public = VerifyingKey::from_bytes(&x.try_into().unwrap()).unwrap();
    let keyid = signer.keyid().to_string();

    let cfg = Config {
        block_ads: false,
        reject_cookies: false,
        domains: None,
        wallet: None,
        dev: false,
        identity: Some(Arc::new(signer)),
    };
    let mut s = Session::new(ChromiumBackend::launch(LaunchOptions::default(), cfg).await.unwrap());
    s.act(Action::Navigate { url: format!("http://127.0.0.1:{page}/") }).await.unwrap();
    let mut text = String::new();
    for _ in 0..20 {
        text = s.observe(Mode::Read).await.unwrap();
        if !text.contains("waiting") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    s.backend.close().await;
    assert!(text.contains("cross-site said: api ok"), "the signed cross-site request still works: {text}");

    let seen = seen.lock().unwrap();
    for want in [(page, "/"), (api, "/data")] {
        let (port, _, headers) = seen
            .iter()
            .find(|(port, path, _)| (*port, path.as_str()) == want)
            .unwrap_or_else(|| panic!("no request for {want:?}: {seen:?}"));
        let get = |n: &str| headers.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str()).unwrap();
        assert_eq!(get("signature-agent"), "\"https://bots.example.com\"");
        let params = get("signature-input").strip_prefix("sig1=").unwrap();
        assert!(params.contains(&format!("keyid=\"{keyid}\"")) && params.contains("tag=\"web-bot-auth\""));
        // Signed for this request's own host and port.
        let base = format!(
            "\"@authority\": 127.0.0.1:{port}\n\"signature-agent\": {}\n\"@signature-params\": {params}",
            get("signature-agent")
        );
        let raw = B64.decode(get("signature").strip_prefix("sig1=:").unwrap().strip_suffix(':').unwrap()).unwrap();
        public.verify(base.as_bytes(), &Signature::from_bytes(&raw.try_into().unwrap())).unwrap();
    }
}
