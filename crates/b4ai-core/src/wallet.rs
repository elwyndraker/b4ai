//! How a browser engine talks to the agent's wallet, without depending on
//! wallet code: web3 apps in the page ask the wallet things, and pages can
//! ask to be paid (HTTP 402 / x402).

use std::future::Future;
use std::pin::Pin;

use serde_json::Value;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A page answered "402 Payment Required".
#[derive(Clone, Debug)]
pub struct PaymentRequired {
    pub url: String,
    /// Response headers, names lowercased.
    pub headers: Vec<(String, String)>,
    pub body: String,
}

/// What to send when loading the page again, once paid.
#[derive(Clone, Debug)]
pub struct PaidHeader {
    pub name: String,
    pub value: String,
    /// For the agent, e.g. "paid 0.01 USDC on base to 0xabc…".
    pub summary: String,
}

pub trait WalletProvider: Send + Sync {
    /// JavaScript placed in every page before the page's own scripts, which
    /// offers the wallet to web3 apps. `binding` is the function it calls to
    /// reach us and `resolve` the function we call back. `None` when apps
    /// may not use the wallet.
    fn page_script(&self, binding: &str, resolve: &str) -> Option<String>;

    /// A request from a web3 app on `origin` (computed by the browser, never
    /// taken from the page): `{"family": "evm"|"solana", "method": ..., "params": ...}`.
    fn request<'a>(&'a self, origin: &'a str, request: Value) -> BoxFuture<'a, Result<Value, String>>;

    /// Pay for a page that asked for payment. `Ok(None)` when it is not a
    /// payment request this wallet can handle.
    fn pay_page<'a>(&'a self, req: &'a PaymentRequired) -> BoxFuture<'a, Result<Option<PaidHeader>, String>>;

    /// Why pages on this site must not load (it is on a scam list), if so.
    fn blocked_site(&self, host: &str) -> Option<String>;
}
