//! Money paths against local mock servers: x402 payments (EVM and Solana),
//! spending limits, and transfers. The mocks verify the cryptography: they
//! recover the signer of every signature and decode every transaction.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use alloy::consensus::{SignableTransaction, TxEnvelope};
use alloy::eips::eip2718::Decodable2718;
use alloy::primitives::{B256, U256};
use alloy::signers::Signature;
use b4ai_guard::approve::BoxFuture;
use b4ai_guard::{ApprovalRequest, Approver, Decision, WalletPolicy};
use b4ai_wallet::scam::ScamLists;
use b4ai_wallet::{AgentWallet, Family, Keystore, evm, solana};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const TEST_KEY: &str = "ac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80";
const TEST_KEY_ADDR: &str = "0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266";
const BASE_USDC: &str = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913";
const SOLANA_USDC: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
const PAY_TO: &str = "0x209693Bc6afc0C5328bA36FaF03C514EF312287C";

/// Answers yes or no, and remembers what it was asked.
struct Person {
    yes: bool,
    asked: Mutex<Vec<String>>,
}

impl Approver for Person {
    fn approve<'a>(&'a self, req: &'a ApprovalRequest) -> BoxFuture<'a, Decision> {
        self.asked.lock().unwrap().push(req.summary.clone());
        let d = if self.yes { Decision::Approved } else { Decision::Denied };
        Box::pin(async move { d })
    }
}

type Handler =
    Arc<dyn Fn(&str, &str, &HashMap<String, String>, &str) -> (u16, Vec<(String, String)>, String) + Send + Sync>;

/// A tiny HTTP server: handler(method, path, headers, body) -> (status, headers, body).
async fn serve(handler: Handler) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { break };
            let handler = handler.clone();
            tokio::spawn(async move {
                let mut buf = vec![];
                let mut chunk = [0u8; 8192];
                let (head_end, length) = loop {
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..i]).to_lowercase();
                        let len = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .map(|v| v.trim().parse().unwrap_or(0))
                            .unwrap_or(0);
                        break (i + 4, len);
                    }
                };
                while buf.len() < head_end + length {
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                let body = String::from_utf8_lossy(&buf[head_end..]).to_string();
                let mut lines = head.lines();
                let first: Vec<&str> = lines.next().unwrap_or_default().split_whitespace().collect();
                let headers: HashMap<String, String> = lines
                    .filter_map(|l| l.split_once(':').map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_string())))
                    .collect();
                let (status, extra, out) = handler(first[0], first[1], &headers, &body);
                let mut resp = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
                    out.len()
                );
                for (k, v) in extra {
                    resp.push_str(&format!("{k}: {v}\r\n"));
                }
                resp.push_str("\r\n");
                resp.push_str(&out);
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}")
}

fn temp_dir() -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("b4ai-pay-test-{}-{}", std::process::id(), rand_u64()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn rand_u64() -> u64 {
    let mut b = [0u8; 8];
    getrandom::fill(&mut b).unwrap();
    u64::from_le_bytes(b)
}

/// A wallet with the Anvil test key (EVM) and a fixed Solana key, using
/// `rpc` for every network.
fn wallet(person: Arc<Person>, rpc: &str, policy: impl FnOnce(&mut WalletPolicy)) -> (AgentWallet, std::path::PathBuf) {
    let dir = temp_dir();
    let ks = Keystore::open_in(&dir).unwrap();
    ks.import("evm", Family::Evm, TEST_KEY, "pw").unwrap();
    ks.import("sol", Family::Solana, &bs58::encode([5u8; 32]).into_string(), "pw").unwrap();
    let mut p = WalletPolicy::default();
    for n in ["base", "solana"] {
        p.rpc.insert(n.into(), format!("{rpc}/rpc"));
    }
    policy(&mut p);
    // SAFETY: tests set the same value; nothing reads it concurrently in a conflicting way.
    unsafe { std::env::set_var("B4AI_WALLET_PASSPHRASE", "pw") };
    let w = AgentWallet::new(p, ks, person, None).unwrap();
    w.set_scam_lists(ScamLists::from_sources(
        None,
        Some(br#"["scam.example"]"#),
        Some(br#"["0x000000000000000000000000000000000000bad1"]"#),
        None,
    ));
    (w, dir)
}

/// An x402 resource that costs `amount` USDC units on Base, and
/// verifies the payment signature like a facilitator would.
fn evm_resource(amount: u64, version: u64, seen: Arc<Mutex<Vec<Value>>>) -> Handler {
    Arc::new(move |_m, path, headers, _body| {
        if path != "/paid" {
            return (404, vec![], "{}".into());
        }
        let requirement = json!({ "scheme": "exact", "network": if version == 2 { "eip155:8453" } else { "base" },
            "amount": amount.to_string(), "maxAmountRequired": amount.to_string(), "asset": BASE_USDC, "payTo": PAY_TO,
            "maxTimeoutSeconds": 120, "description": "Weather report", "extra": { "name": "USDC", "version": "2" } });
        let challenge = json!({ "x402Version": version, "accepts": [requirement], "resource": { "url": "/paid" } });
        let sent = headers.get(if version == 2 { "payment-signature" } else { "x-payment" });
        let Some(sent) = sent else {
            let mut h = vec![];
            if version == 2 {
                h.push(("PAYMENT-REQUIRED".to_string(), B64.encode(challenge.to_string())));
            }
            return (402, h, challenge.to_string());
        };
        let payment: Value = serde_json::from_slice(&B64.decode(sent).unwrap()).unwrap();
        seen.lock().unwrap().push(payment.clone());
        let a = &payment["payload"]["authorization"];
        let td = evm::transfer_authorization(
            "USDC",
            "2",
            8453,
            evm::addr(BASE_USDC).unwrap(),
            evm::addr(a["from"].as_str().unwrap()).unwrap(),
            evm::addr(a["to"].as_str().unwrap()).unwrap(),
            U256::from_str_radix(a["value"].as_str().unwrap(), 10).unwrap(),
            a["validAfter"].as_str().unwrap().parse().unwrap(),
            a["validBefore"].as_str().unwrap().parse().unwrap(),
            B256::from_slice(&evm::unhex(a["nonce"].as_str().unwrap()).unwrap()),
        )
        .unwrap();
        let sig = Signature::from_raw(&evm::unhex(payment["payload"]["signature"].as_str().unwrap()).unwrap()).unwrap();
        let signer = sig.recover_address_from_prehash(&td.eip712_signing_hash().unwrap()).unwrap();
        let ok = signer.to_checksum(None) == TEST_KEY_ADDR
            && a["to"] == PAY_TO
            && a["value"].as_str() == Some(amount.to_string().as_str());
        if !ok {
            return (402, vec![], json!({ "error": "invalid_signature" }).to_string());
        }
        let settle = B64.encode(json!({ "success": true, "transaction": "0xsettled", "network": "base" }).to_string());
        (200, vec![("X-PAYMENT-RESPONSE".into(), settle)], json!({ "forecast": "sunny" }).to_string())
    })
}

#[tokio::test]
async fn x402_evm_small_payment_goes_through_without_asking() {
    for version in [1, 2] {
        let seen = Arc::new(Mutex::new(vec![]));
        let url = serve(evm_resource(50_000, version, seen.clone())).await; // $0.05
        let person = Arc::new(Person { yes: false, asked: Default::default() });
        // Automatic payments are off by default; this tests the opt-in.
        let (w, dir) = wallet(person.clone(), &url, |p| p.auto_pay_up_to_usd = 0.10);
        let out = w.fetch(&format!("{url}/paid"), "GET", None, None).await.unwrap();
        assert!(out.contains("signed a payment of $0.05"), "v{version}: {out}");
        assert!(out.contains("payment accepted and settled: transaction 0xsettled"), "v{version}: {out}");
        assert!(out.contains("sunny"));
        assert!(person.asked.lock().unwrap().is_empty(), "under the auto limit, nobody is asked");
        assert_eq!(seen.lock().unwrap()[0]["x402Version"], version);
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[tokio::test]
async fn x402_larger_payments_ask_and_hard_limits_refuse() {
    let seen = Arc::new(Mutex::new(vec![]));
    let url = serve(evm_resource(500_000, 1, seen.clone())).await; // $0.50
    // The person says no: nothing is signed.
    let no = Arc::new(Person { yes: false, asked: Default::default() });
    let (w, dir) = wallet(no.clone(), &url, |_| {});
    let err = w.fetch(&format!("{url}/paid"), "GET", None, None).await.unwrap_err().to_string();
    assert!(err.contains("the user said no") && err.contains("pay $0.50"), "{err}");
    assert!(no.asked.lock().unwrap()[0].contains("for \"Weather report\""));
    assert!(seen.lock().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(dir);

    // Yes: paid.
    let yes = Arc::new(Person { yes: true, asked: Default::default() });
    let (w, dir) = wallet(yes.clone(), &url, |_| {});
    assert!(w.fetch(&format!("{url}/paid"), "GET", None, None).await.unwrap().contains("settled"));
    // A cap given by the agent is respected.
    let err = w.fetch(&format!("{url}/paid"), "GET", None, Some(0.10)).await.unwrap_err().to_string();
    assert!(err.contains("more than the $0.10"), "{err}");
    let _ = std::fs::remove_dir_all(dir);

    // Over the per-payment hard limit: refused even though the person would say yes.
    let (w, dir) = wallet(yes.clone(), &url, |p| p.max_payment_usd = 0.25);
    let err = w.fetch(&format!("{url}/paid"), "GET", None, None).await.unwrap_err().to_string();
    assert!(err.contains("over the limit of $0.25 per payment"), "{err}");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn x402_refuses_unknown_networks_and_scam_sites() {
    let handler: Handler = Arc::new(|_, _, _, _| {
        let c = json!({ "x402Version": 1, "accepts": [{ "scheme": "exact", "network": "ethereum", "maxAmountRequired": "1",
            "asset": "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", "payTo": PAY_TO }] });
        (402, vec![], c.to_string())
    });
    let url = serve(handler).await;
    let (w, dir) = wallet(Arc::new(Person { yes: true, asked: Default::default() }), &url, |_| {});
    let err = w.fetch(&format!("{url}/x"), "GET", None, None).await.unwrap_err().to_string();
    assert!(err.contains("not enabled"), "ethereum is off by default: {err}");
    let err = w.fetch("http://scam.example/x", "GET", None, None).await.unwrap_err().to_string();
    assert!(err.contains("known crypto scam"), "{err}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A mock EVM node that accepts one signed transaction and checks it.
fn evm_node(raw_seen: Arc<Mutex<Vec<String>>>) -> Handler {
    Arc::new(move |_m, _p, _h, body| {
        let req: Value = serde_json::from_str(body).unwrap_or_default();
        let result = match req["method"].as_str().unwrap_or_default() {
            "eth_getTransactionCount" => json!("0x7"),
            "eth_getBlockByNumber" => json!({ "baseFeePerGas": "0x3b9aca00" }),
            "eth_maxPriorityFeePerGas" => json!("0x5f5e100"),
            "eth_estimateGas" => json!("0xc350"),
            "eth_simulateV1" => json!([{ "calls": [{ "status": "0x1", "logs": [] }] }]),
            "eth_sendRawTransaction" => {
                raw_seen.lock().unwrap().push(req["params"][0].as_str().unwrap().to_string());
                json!("0xabc")
            }
            "eth_getTransactionReceipt" => json!({ "status": "0x1" }),
            other => return (200, vec![], json!({ "jsonrpc": "2.0", "id": req["id"], "error": { "code": -32601, "message": format!("{other} not found") } }).to_string()),
        };
        (200, vec![], json!({ "jsonrpc": "2.0", "id": req["id"], "result": result }).to_string())
    })
}

#[tokio::test]
async fn evm_usdc_transfer_is_asked_signed_and_correct() {
    let raw = Arc::new(Mutex::new(vec![]));
    let url = serve(evm_node(raw.clone())).await;
    let person = Arc::new(Person { yes: true, asked: Default::default() });
    let (w, dir) = wallet(person.clone(), &url, |p| p.max_payment_usd = 2.0);
    let out = w.send("base", PAY_TO, "1.5", "USDC").await.unwrap();
    assert!(out.contains("sent 1.5 USDC") && out.contains("confirmed"), "{out}");
    assert!(person.asked.lock().unwrap()[0].starts_with("send 1.5 USDC to 0x2096"), "{:?}", person.asked);

    let bytes = evm::unhex(&raw.lock().unwrap()[0]).unwrap();
    let env = TxEnvelope::decode_2718(&mut bytes.as_slice()).unwrap();
    let signed = env.as_eip1559().unwrap();
    let tx = signed.tx();
    assert_eq!(
        signed.signature().recover_address_from_prehash(&tx.signature_hash()).unwrap().to_checksum(None),
        TEST_KEY_ADDR
    );
    assert_eq!((tx.chain_id, tx.nonce), (8453, 7));
    assert_eq!(tx.to.to().unwrap().to_checksum(None), BASE_USDC, "a USDC transfer is a call to the USDC contract");
    assert_eq!(&tx.input[..4], &[0xa9, 0x05, 0x9c, 0xbb]);
    assert_eq!(U256::from_be_slice(&tx.input[36..68]), U256::from(1_500_000u64));

    // Scam addresses are refused before anyone is asked.
    let asked = person.asked.lock().unwrap().len();
    let err = w.send("base", "0x000000000000000000000000000000000000bad1", "1", "").await.unwrap_err().to_string();
    assert!(err.contains("known scam address"), "{err}");
    assert_eq!(person.asked.lock().unwrap().len(), asked);
    let _ = std::fs::remove_dir_all(dir);
}

/// A mock Solana node plus an x402 resource priced in USDC.
fn solana_world(seen: Arc<Mutex<Vec<Vec<u8>>>>) -> Handler {
    Arc::new(move |_m, path, headers, body| {
        if path == "/rpc" {
            let req: Value = serde_json::from_str(body).unwrap_or_default();
            let result = match req["method"].as_str().unwrap_or_default() {
                "getAccountInfo" => {
                    json!({ "value": { "owner": solana::TOKEN_PROGRAM, "data": { "parsed": { "info": { "decimals": 6 } } } } })
                }
                "getLatestBlockhash" => json!({ "value": { "blockhash": bs58::encode([4u8; 32]).into_string() } }),
                other => json!({ "unexpected": other }),
            };
            return (200, vec![], json!({ "jsonrpc": "2.0", "id": req["id"], "result": result }).to_string());
        }
        let fee_payer = bs58::encode([1u8; 32]).into_string();
        let pay_to = bs58::encode([2u8; 32]).into_string();
        let Some(sent) = headers.get("payment-signature") else {
            let c = json!({ "x402Version": 2, "accepts": [{ "scheme": "exact", "network": "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp",
                "amount": "20000", "asset": SOLANA_USDC, "payTo": pay_to, "maxTimeoutSeconds": 60, "extra": { "feePayer": fee_payer } }] });
            return (402, vec![("PAYMENT-REQUIRED".into(), B64.encode(c.to_string()))], "{}".into());
        };
        let payment: Value = serde_json::from_slice(&B64.decode(sent).unwrap()).unwrap();
        let tx = B64.decode(payment["payload"]["transaction"].as_str().unwrap()).unwrap();
        seen.lock().unwrap().push(tx);
        (200, vec![], "{\"ok\":true}".into())
    })
}

#[tokio::test]
async fn x402_solana_transaction_is_well_formed_and_signed() {
    let seen = Arc::new(Mutex::new(vec![]));
    let url = serve(solana_world(seen.clone())).await;
    let (w, dir) =
        wallet(Arc::new(Person { yes: false, asked: Default::default() }), &url, |p| p.auto_pay_up_to_usd = 0.10);
    let out = w.fetch(&format!("{url}/paid"), "GET", None, None).await.unwrap();
    assert!(out.contains("signed a payment of $0.02"), "{out}");

    let tx = seen.lock().unwrap()[0].clone();
    let parsed = solana::parse_tx(&tx).unwrap();
    let me = solana::pk(&solana::address_of(&[5u8; 32])).unwrap();
    assert_eq!(parsed.version, Some(0));
    assert_eq!(parsed.keys[0], [1u8; 32], "the facilitator pays the fee");
    assert_eq!(parsed.keys[1], me);
    assert_eq!(&tx[1..65], &[0u8; 64], "the fee payer's signature is left for the facilitator");
    let sig = ed25519_dalek::Signature::from_bytes(tx[65..129].try_into().unwrap());
    ed25519_dalek::VerifyingKey::from_bytes(&me).unwrap().verify_strict(&tx[parsed.message_offset..], &sig).unwrap();
    // compute limit, compute price, then TransferChecked of 20000 units with 6 decimals
    let (_, _, data) = &parsed.instructions[2];
    assert_eq!(data[0], 12);
    assert_eq!(u64::from_le_bytes(data[1..9].try_into().unwrap()), 20_000);
    assert_eq!(data[9], 6);
    let (what, _) = solana::describe(&parsed, &me, SOLANA_USDC);
    assert!(what.starts_with("transfer 0.02 USDC from"), "{what}");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn nothing_is_signed_without_a_person() {
    struct Nobody;
    impl Approver for Nobody {
        fn approve<'a>(&'a self, _: &'a ApprovalRequest) -> BoxFuture<'a, Decision> {
            Box::pin(async { Decision::Unavailable })
        }
    }
    let raw = Arc::new(Mutex::new(vec![]));
    let url = serve(evm_node(raw.clone())).await;
    let dir = temp_dir();
    let ks = Keystore::open_in(&dir).unwrap();
    ks.import("evm", Family::Evm, TEST_KEY, "pw").unwrap();
    let mut p = WalletPolicy::default();
    p.rpc.insert("base".into(), format!("{url}/rpc"));
    unsafe { std::env::set_var("B4AI_WALLET_PASSPHRASE", "pw") };
    let w = AgentWallet::new(p, ks, Arc::new(Nobody), None).unwrap();
    w.set_scam_lists(ScamLists::default());
    let err = w.send("base", PAY_TO, "0.001", "").await.unwrap_err().to_string();
    assert!(err.contains("always need a person's approval"), "{err}");
    assert!(raw.lock().unwrap().is_empty(), "nothing may be sent");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn by_default_every_payment_asks_a_person() {
    let seen = Arc::new(Mutex::new(vec![]));
    let url = serve(evm_resource(10_000, 2, seen.clone())).await; // $0.01
    let person = Arc::new(Person { yes: false, asked: Default::default() });
    let (w, dir) = wallet(person.clone(), &url, |_| {});
    let err = w.fetch(&format!("{url}/paid"), "GET", None, None).await.unwrap_err().to_string();
    assert!(err.contains("the user said no"), "{err}");
    assert_eq!(person.asked.lock().unwrap().len(), 1, "even $0.01 is shown to a person");
    assert!(seen.lock().unwrap().is_empty(), "nothing was paid");
    let _ = std::fs::remove_dir_all(dir);
}
