//! A minimal JSON-RPC client for EVM and Solana nodes.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, Result};
use serde_json::{Value, json};

#[derive(Debug)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (code {})", self.message, self.code)
    }
}

impl std::error::Error for RpcError {}

pub struct Rpc {
    http: reqwest::Client,
    pub url: String,
    next_id: AtomicU64,
}

impl Rpc {
    pub fn new(http: reqwest::Client, url: &str) -> Self {
        Self { http, url: url.to_string(), next_id: AtomicU64::new(1) }
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let body = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let resp = self
            .http
            .post(&self.url)
            .json(&body)
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .with_context(|| format!("contacting the network ({method})"))?;
        let status = resp.status();
        let v: Value = resp.json().await.with_context(|| format!("network answered {status} to {method}"))?;
        if let Some(e) = v.get("error") {
            return Err(RpcError {
                code: e["code"].as_i64().unwrap_or(0),
                message: e["message"].as_str().unwrap_or("unknown error").to_string(),
            }
            .into());
        }
        Ok(v["result"].clone())
    }
}

/// The node does not offer this method.
pub fn is_unsupported(e: &anyhow::Error) -> bool {
    e.downcast_ref::<RpcError>().is_some_and(|r| {
        r.code == -32601
            || r.code == -32600
            || r.message.contains("not found")
            || r.message.contains("not supported")
            || r.message.contains("does not exist")
    })
}
