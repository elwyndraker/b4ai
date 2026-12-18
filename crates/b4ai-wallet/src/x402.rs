//! x402: paying for web resources over HTTP 402.
//!
//! A server answers `402 Payment Required` with what it accepts (network,
//! token, amount, recipient). The client signs a payment and repeats the
//! request with it in a header; the server (or its facilitator) settles it.
//!
//! Version 1 sends requirements in the JSON body and the payment in
//! `X-PAYMENT`; version 2 uses the `PAYMENT-REQUIRED` / `PAYMENT-SIGNATURE`
//! headers and CAIP-2 network ids. Both are read; the reply uses the
//! version the server spoke.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use serde_json::{Value, json};

#[derive(Clone, Debug)]
pub struct Requirement {
    pub scheme: String,
    pub network: String,
    /// In the token's base units.
    pub amount: String,
    pub asset: String,
    pub pay_to: String,
    pub max_timeout_seconds: u64,
    pub extra: Value,
    pub description: String,
    pub raw: Value,
}

#[derive(Clone, Debug)]
pub struct Challenge {
    pub version: u64,
    pub accepts: Vec<Requirement>,
    pub resource: Value,
    pub error: String,
}

/// Read a 402 response. `None` if it isn't an x402 challenge.
pub fn parse(headers: &[(String, String)], body: &str) -> Option<Challenge> {
    let header = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("payment-required")).map(|(_, v)| v.as_str());
    let v: Value = match header {
        Some(h) => serde_json::from_slice(&B64.decode(h.trim()).ok()?).ok()?,
        None => serde_json::from_str(body).ok()?,
    };
    let accepts: Vec<Requirement> = v["accepts"]
        .as_array()?
        .iter()
        .filter_map(|r| {
            Some(Requirement {
                scheme: r["scheme"].as_str()?.to_string(),
                network: r["network"].as_str()?.to_string(),
                amount: r["amount"].as_str().or_else(|| r["maxAmountRequired"].as_str())?.to_string(),
                asset: r["asset"].as_str().unwrap_or_default().to_string(),
                pay_to: r["payTo"].as_str()?.to_string(),
                max_timeout_seconds: r["maxTimeoutSeconds"].as_u64().unwrap_or(60),
                extra: r["extra"].clone(),
                description: r["description"]
                    .as_str()
                    .or_else(|| v["resource"]["description"].as_str())
                    .unwrap_or_default()
                    .to_string(),
                raw: r.clone(),
            })
        })
        .collect();
    if accepts.is_empty() {
        return None;
    }
    Some(Challenge {
        version: v["x402Version"].as_u64().unwrap_or(if header.is_some() { 2 } else { 1 }),
        accepts,
        resource: v["resource"].clone(),
        error: v["error"].as_str().unwrap_or_default().to_string(),
    })
}

/// The header to send with the paid request: (name, value).
pub fn payment_header(ch: &Challenge, req: &Requirement, payload: Value) -> (String, String) {
    if ch.version >= 2 {
        let body =
            json!({ "x402Version": ch.version, "resource": ch.resource, "accepted": req.raw, "payload": payload });
        ("PAYMENT-SIGNATURE".into(), B64.encode(body.to_string()))
    } else {
        let body = json!({ "x402Version": 1, "scheme": req.scheme, "network": req.network, "payload": payload });
        ("X-PAYMENT".into(), B64.encode(body.to_string()))
    }
}

/// The server's settlement report, if it sent one.
pub fn settlement(headers: &[(String, String)]) -> Option<Value> {
    let (_, v) = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("x-payment-response") || k.eq_ignore_ascii_case("payment-response"))?;
    serde_json::from_slice(&B64.decode(v.trim()).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_1_body() {
        let body = r#"{"x402Version":1,"error":"X-PAYMENT header is required","accepts":[{"scheme":"exact","network":"base",
            "maxAmountRequired":"10000","resource":"https://api.example/weather","description":"Weather","mimeType":"application/json",
            "payTo":"0x209693Bc6afc0C5328bA36FaF03C514EF312287C","maxTimeoutSeconds":60,
            "asset":"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913","extra":{"name":"USDC","version":"2"}}]}"#;
        let ch = parse(&[], body).unwrap();
        assert_eq!((ch.version, ch.accepts[0].amount.as_str(), ch.accepts[0].network.as_str()), (1, "10000", "base"));
        let (name, value) = payment_header(&ch, &ch.accepts[0], json!({ "signature": "0x" }));
        assert_eq!(name, "X-PAYMENT");
        let sent: Value = serde_json::from_slice(&B64.decode(value).unwrap()).unwrap();
        assert_eq!(sent["network"], "base");
    }

    #[test]
    fn version_2_header() {
        let req = json!({ "x402Version": 2, "resource": { "url": "https://api.example/x", "description": "Report" },
            "accepts": [{ "scheme": "exact", "network": "eip155:8453", "amount": "250000", "asset": "0x036C",
                          "payTo": "0xabc", "maxTimeoutSeconds": 120 }] });
        let headers = vec![("payment-required".to_string(), B64.encode(req.to_string()))];
        let ch = parse(&headers, "").unwrap();
        assert_eq!(
            (ch.version, ch.accepts[0].amount.as_str(), ch.accepts[0].description.as_str()),
            (2, "250000", "Report")
        );
        assert_eq!(payment_header(&ch, &ch.accepts[0], json!({})).0, "PAYMENT-SIGNATURE");
        assert!(parse(&[], "<html>not paid</html>").is_none());
    }

    #[test]
    fn settlement_header() {
        let s = json!({ "success": true, "transaction": "0xfeed", "network": "base" });
        let h = vec![("x-payment-response".to_string(), B64.encode(s.to_string()))];
        assert_eq!(settlement(&h).unwrap()["transaction"], "0xfeed");
    }
}
