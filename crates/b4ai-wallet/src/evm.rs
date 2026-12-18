//! EVM wallets: keys, balances, transfers, simulation, and plain-English
//! descriptions of what a transaction or signature would do.

use std::str::FromStr;

use alloy::consensus::{SignableTransaction, TxEip1559, TxEnvelope};
use alloy::eips::eip2718::Encodable2718;
use alloy::primitives::{Address, B256, Bytes, TxKind, U256, keccak256};
use alloy::signers::SignerSync;
use alloy::signers::local::PrivateKeySigner;
use alloy_dyn_abi::TypedData;
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

use crate::networks::Network;
use crate::rpc::{Rpc, is_unsupported};
use crate::{fmt_units, parse_units};

pub fn address_of(secret: &[u8; 32]) -> Result<String> {
    let s = PrivateKeySigner::from_bytes(&B256::from(*secret)).map_err(|_| anyhow!("not a valid EVM private key"))?;
    Ok(s.address().to_checksum(None))
}

pub struct EvmWallet {
    signer: PrivateKeySigner,
}

impl EvmWallet {
    pub fn new(secret: &[u8; 32]) -> Result<Self> {
        Ok(Self { signer: PrivateKeySigner::from_bytes(&B256::from(*secret)).map_err(|_| anyhow!("bad EVM key"))? })
    }

    pub fn address(&self) -> Address {
        self.signer.address()
    }

    /// EIP-191 `personal_sign`.
    pub fn sign_message(&self, msg: &[u8]) -> Result<String> {
        Ok(hex(&self.signer.sign_message_sync(msg)?.as_bytes()))
    }

    /// EIP-712 `eth_signTypedData_v4`.
    pub fn sign_typed(&self, data: &TypedData) -> Result<String> {
        let hash = data.eip712_signing_hash().map_err(|e| anyhow!("bad typed data: {e}"))?;
        Ok(hex(&self.signer.sign_hash_sync(&hash)?.as_bytes()))
    }

    pub fn sign_tx(&self, tx: TxEip1559) -> Result<(String, String)> {
        let sig = self.signer.sign_hash_sync(&tx.signature_hash())?;
        let signed = tx.into_signed(sig);
        let hash = format!("{:#x}", signed.hash());
        let raw = TxEnvelope::from(signed).encoded_2718();
        Ok((hex(&raw), hash))
    }
}

pub fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(2 + bytes.len() * 2);
    s.push_str("0x");
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

pub fn unhex(s: &str) -> Result<Vec<u8>> {
    let s = s.trim().trim_start_matches("0x");
    anyhow::ensure!(s.len().is_multiple_of(2), "odd-length hex");
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|_| anyhow!("not hex"))).collect()
}

fn quantity(v: &Value) -> Result<U256> {
    match v {
        Value::String(s) if s.starts_with("0x") => {
            U256::from_str_radix(s.trim_start_matches("0x"), 16).map_err(|_| anyhow!("bad number {s}"))
        }
        Value::String(s) => U256::from_str(s).map_err(|_| anyhow!("bad number {s}")),
        Value::Number(n) => Ok(U256::from(n.as_u64().context("bad number")?)),
        Value::Null => Ok(U256::ZERO),
        other => bail!("bad number {other}"),
    }
}

fn u64_of(v: &Value) -> Result<u64> {
    quantity(v)?.try_into().map_err(|_| anyhow!("number too large"))
}

pub fn addr(s: &str) -> Result<Address> {
    Address::from_str(s.trim()).map_err(|_| anyhow!("'{s}' is not an EVM address"))
}

/// Talks to one EVM network.
pub struct Chain<'a> {
    pub net: &'a Network,
    pub rpc: Rpc,
}

/// A token amount that moves in or out of the wallet.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub token: String,
    pub amount: String,
    pub incoming: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Simulation {
    /// The node could run the simulation.
    pub ran: bool,
    /// The transaction would fail, and why.
    pub fails: Option<String>,
    pub changes: Vec<Change>,
    /// Permissions granted to others (token approvals).
    pub grants: Vec<String>,
}

const TRANSFER_TOPIC: &str = "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";
const APPROVAL_TOPIC: &str = "0x8c5be1e5ebec7d5bd14f71427d1e84f3dd0314c0f7b2291e5b200ac8c7c3b925";
const APPROVAL_FOR_ALL_TOPIC: &str = "0x17307eab39ab6107e8899845ad3d59bd9653f200f220920489ca2b5937696c31";
const NATIVE_MARKER: &str = "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";

impl<'a> Chain<'a> {
    pub fn new(http: reqwest::Client, net: &'a Network) -> Self {
        Self { net, rpc: Rpc::new(http, &net.rpc) }
    }

    pub async fn balance(&self, who: Address) -> Result<U256> {
        quantity(&self.rpc.call("eth_getBalance", json!([who, "latest"])).await?)
    }

    pub async fn token_balance(&self, token: Address, who: Address) -> Result<U256> {
        let data = format!("0x70a08231{:0>64}", format!("{who:x}").trim_start_matches("0x"));
        let r = self.rpc.call("eth_call", json!([{ "to": token, "data": data }, "latest"])).await?;
        let bytes = unhex(r.as_str().unwrap_or("0x"))?;
        Ok(if bytes.len() >= 32 { U256::from_be_slice(&bytes[..32]) } else { U256::ZERO })
    }

    /// Symbol and decimals of a token, for showing amounts.
    pub async fn token_info(&self, token: Address) -> (String, u8) {
        if format!("{token:#x}").eq_ignore_ascii_case(self.net.usdc) {
            return ("USDC".into(), 6);
        }
        let call = |sel: &str| self.rpc.call("eth_call", json!([{ "to": token, "data": sel }, "latest"]));
        let symbol = match call("0x95d89b41").await.ok().and_then(|v| v.as_str().and_then(|s| unhex(s).ok())) {
            Some(b) if b.len() >= 96 => {
                let len = (U256::from_be_slice(&b[32..64]).to::<u64>() as usize).min(32);
                String::from_utf8_lossy(&b[64..64 + len]).trim_matches(char::from(0)).to_string()
            }
            Some(b) if b.len() == 32 => String::from_utf8_lossy(&b).trim_matches(char::from(0)).to_string(),
            _ => short(&format!("{token:#x}")),
        };
        let decimals = call("0x313ce567")
            .await
            .ok()
            .and_then(|v| v.as_str().and_then(|s| unhex(s).ok()))
            .filter(|b| b.len() >= 32)
            .map(|b| b[31])
            .unwrap_or(18);
        (symbol, decimals)
    }

    /// Fill in nonce, fees and gas for a transaction from `from`.
    pub async fn prepare(
        &self,
        from: Address,
        to: Option<Address>,
        value: U256,
        data: Vec<u8>,
        gas: Option<u64>,
    ) -> Result<TxEip1559> {
        let nonce = u64_of(&self.rpc.call("eth_getTransactionCount", json!([from, "pending"])).await?)?;
        let block = self.rpc.call("eth_getBlockByNumber", json!(["latest", false])).await?;
        let (max_fee, priority) =
            match (block.get("baseFeePerGas"), self.rpc.call("eth_maxPriorityFeePerGas", json!([])).await) {
                (Some(base), Ok(p)) if !base.is_null() => {
                    let (base, p) = (u64_of(base)? as u128, u64_of(&p)? as u128);
                    (base * 2 + p, p)
                }
                _ => {
                    let price = u64_of(&self.rpc.call("eth_gasPrice", json!([])).await?)? as u128;
                    (price, price)
                }
            };
        let mut call = json!({ "from": from, "value": format!("{value:#x}"), "data": hex(&data) });
        if let Some(to) = to {
            call["to"] = json!(to);
        }
        let gas_limit = match gas {
            Some(g) => g,
            None => {
                let est = self
                    .rpc
                    .call("eth_estimateGas", json!([call]))
                    .await
                    .map_err(|e| anyhow!("this transaction would fail: {e}"))?;
                u64_of(&est)? * 12 / 10 + 1000
            }
        };
        Ok(TxEip1559 {
            chain_id: self.net.chain_id,
            nonce,
            gas_limit,
            max_fee_per_gas: max_fee,
            max_priority_fee_per_gas: priority,
            to: to.map(TxKind::Call).unwrap_or(TxKind::Create),
            value,
            access_list: Default::default(),
            input: Bytes::from(data),
        })
    }

    /// Run the transaction against the current chain state without sending it.
    pub async fn simulate(&self, from: Address, tx: &TxEip1559) -> Simulation {
        let mut call = json!({ "from": from, "value": format!("{:#x}", tx.value), "data": hex(&tx.input), "gas": format!("{:#x}", tx.gas_limit) });
        if let TxKind::Call(to) = tx.to {
            call["to"] = json!(to);
        }
        let params = json!([{ "blockStateCalls": [{ "calls": [call.clone()] }], "traceTransfers": true, "validation": false }, "latest"]);
        match self.rpc.call("eth_simulateV1", params).await {
            Ok(r) => self.read_simulation(from, &r[0]["calls"][0]).await,
            Err(e) if is_unsupported(&e) => {
                // Older nodes: at least find out whether it would fail.
                let mut sim = Simulation::default();
                if let Err(e) = self.rpc.call("eth_call", json!([call, "latest"])).await {
                    sim.ran = true;
                    sim.fails = Some(e.to_string());
                }
                sim
            }
            Err(_) => Simulation::default(),
        }
    }

    async fn read_simulation(&self, me: Address, call: &Value) -> Simulation {
        let mut sim = Simulation { ran: true, ..Default::default() };
        if call["status"] == "0x0" || !call["error"].is_null() {
            sim.fails = Some(call["error"]["message"].as_str().unwrap_or("it reverts").to_string());
            return sim;
        }
        let me_topic = format!("0x{:0>64}", format!("{me:x}").trim_start_matches("0x"));
        for log in call["logs"].as_array().into_iter().flatten() {
            let topics: Vec<String> = log["topics"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|t| t.as_str().map(|s| s.to_lowercase()))
                .collect();
            let Some(t0) = topics.first() else { continue };
            let contract = log["address"].as_str().unwrap_or_default().to_lowercase();
            let data = unhex(log["data"].as_str().unwrap_or("0x")).unwrap_or_default();
            let word = |i: usize| {
                if data.len() >= 32 * (i + 1) { U256::from_be_slice(&data[32 * i..32 * (i + 1)]) } else { U256::ZERO }
            };
            let topic_addr = |i: usize| topics.get(i).map(|t| format!("0x{}", &t[26..])).unwrap_or_default();
            if *t0 == TRANSFER_TOPIC && topics.len() >= 3 {
                let (from, to) = (topics[1] == me_topic, topics[2] == me_topic);
                if !from && !to {
                    continue;
                }
                let (token, amount) = if contract == NATIVE_MARKER {
                    (self.net.native.to_string(), fmt_units(word(0), self.net.native_decimals))
                } else if topics.len() == 4 {
                    (
                        "NFT".to_string(),
                        format!(
                            "#{} from {}",
                            U256::from_str_radix(&topics[3][2..], 16).unwrap_or_default(),
                            short(&contract)
                        ),
                    )
                } else {
                    let (sym, dec) = self.token_info(addr(&contract).unwrap_or_default()).await;
                    (sym, fmt_units(word(0), dec))
                };
                sim.changes.push(Change { token, amount, incoming: to && !from });
            } else if *t0 == APPROVAL_TOPIC && topics.len() >= 3 && topics[1] == me_topic {
                let (sym, dec) = self.token_info(addr(&contract).unwrap_or_default()).await;
                let amount =
                    if topics.len() == 4 { "an NFT".to_string() } else { describe_allowance(word(0), &sym, dec) };
                sim.grants.push(format!("lets {} spend {amount}", short(&topic_addr(2))));
            } else if *t0 == APPROVAL_FOR_ALL_TOPIC
                && topics.len() >= 3
                && topics[1] == me_topic
                && word(0) != U256::ZERO
            {
                sim.grants.push(format!(
                    "gives {} control of ALL your NFTs in collection {}",
                    short(&topic_addr(2)),
                    short(&contract)
                ));
            }
        }
        sim
    }

    pub async fn send_raw(&self, raw: &str) -> Result<String> {
        let r = self.rpc.call("eth_sendRawTransaction", json!([raw])).await?;
        Ok(r.as_str().unwrap_or_default().to_string())
    }

    /// Wait (up to a minute) for the transaction to be included. `Some(true)` = succeeded.
    pub async fn wait(&self, hash: &str) -> Option<bool> {
        for _ in 0..30 {
            if let Ok(r) = self.rpc.call("eth_getTransactionReceipt", json!([hash])).await
                && !r.is_null()
            {
                return Some(r["status"] == "0x1");
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
        None
    }

    pub async fn proxy(&self, method: &str, params: Value) -> Result<Value> {
        self.rpc.call(method, params).await
    }
}

/// Call data for an ERC-20 `transfer(to, amount)`.
pub fn erc20_transfer(to: Address, amount: U256) -> Vec<u8> {
    let mut d = vec![0xa9, 0x05, 0x9c, 0xbb];
    d.extend_from_slice(&[0u8; 12]);
    d.extend_from_slice(to.as_slice());
    d.extend_from_slice(&amount.to_be_bytes::<32>());
    d
}

/// Plain-English description of call data, and whether it's risky.
pub fn describe_call(to: Option<Address>, value: U256, data: &[u8], native: &str) -> (String, Vec<String>) {
    let mut warnings = vec![];
    let send = if value > U256::ZERO { format!("send {} {native}", fmt_units(value, 18)) } else { String::new() };
    let Some(to) = to else {
        return (
            format!("deploy a new contract{}", if send.is_empty() { String::new() } else { format!(" and {send}") }),
            warnings,
        );
    };
    let to_s = short(&format!("{to:#x}"));
    if data.is_empty() {
        return (
            if send.is_empty() { format!("send an empty transaction to {to_s}") } else { format!("{send} to {to_s}") },
            warnings,
        );
    }
    if data.len() < 4 {
        return (format!("call contract {to_s}"), warnings);
    }
    let word = |i: usize| data.get(4 + 32 * i..4 + 32 * (i + 1)).map(U256::from_be_slice).unwrap_or_default();
    let addr_arg = |i: usize| data.get(4 + 32 * i + 12..4 + 32 * (i + 1)).map(|b| short(&hex(b))).unwrap_or_default();
    let what = match &data[..4] {
        [0xa9, 0x05, 0x9c, 0xbb] => format!("transfer {} token units (token {to_s}) to {}", word(1), addr_arg(0)),
        [0x09, 0x5e, 0xa7, 0xb3] | [0x39, 0x50, 0x93, 0x51] => {
            let amount = word(1);
            if is_unlimited(amount) {
                warnings.push(format!(
                    "UNLIMITED token approval: {} could take all of this token from the wallet, now or later",
                    addr_arg(0)
                ));
            }
            format!(
                "allow {} to spend {} of token {to_s}",
                addr_arg(0),
                if is_unlimited(amount) { "an unlimited amount".to_string() } else { format!("{amount} units") }
            )
        }
        [0x23, 0xb8, 0x72, 0xdd] => format!("move tokens (token {to_s}) from {} to {}", addr_arg(0), addr_arg(1)),
        [0xa2, 0x2c, 0xb4, 0x65] => {
            if word(1) != U256::ZERO {
                warnings.push(format!(
                    "gives {} control of ALL NFTs in collection {to_s}; a common way scams drain wallets",
                    addr_arg(0)
                ));
                format!("let {} move ALL your NFTs in collection {to_s}", addr_arg(0))
            } else {
                format!("remove {}'s access to your NFTs in {to_s}", addr_arg(0))
            }
        }
        sel => format!("call contract {to_s} (function {})", hex(sel)),
    };
    (if send.is_empty() { what } else { format!("{what}, and {send}") }, warnings)
}

fn is_unlimited(amount: U256) -> bool {
    amount >= U256::from(1u8) << 128
}

fn describe_allowance(amount: U256, sym: &str, dec: u8) -> String {
    if is_unlimited(amount) {
        format!("an UNLIMITED amount of {sym}")
    } else {
        format!("{} {sym}", fmt_units(amount, dec))
    }
}

pub fn short(a: &str) -> String {
    if a.len() > 12 { format!("{}…{}", &a[..6], &a[a.len() - 4..]) } else { a.to_string() }
}

/// What a typed-data signature (EIP-712) would allow, with warnings.
/// `chain_id` is the network the app is on; a mismatch is refused.
pub fn describe_typed(td: &TypedData, chain_id: u64) -> Result<(String, Vec<String>)> {
    if let Some(c) = td.domain.chain_id
        && c != U256::from(chain_id)
    {
        bail!("the signature request is for chain {c}, but the app is on chain {chain_id}");
    }
    let m = &td.message;
    let app = td.domain.name.clone().map(|n| n.to_string()).unwrap_or_else(|| "an app".into());
    let contract = td.domain.verifying_contract.map(|c| short(&format!("{c:#x}"))).unwrap_or_default();
    let field = |v: &Value, k: &str| {
        v.get(k).map(|x| x.as_str().map(String::from).unwrap_or_else(|| x.to_string())).unwrap_or_default()
    };
    let amount = |s: String| U256::from_str(&s).unwrap_or_default();
    let mut warnings = vec![];
    let what = match td.primary_type.as_str() {
        "Permit" => {
            let value = amount(field(m, "value"));
            if is_unlimited(value) {
                warnings.push("UNLIMITED spending permission".into());
            }
            warnings.push("a permit lets someone take tokens later without another approval".into());
            format!(
                "let {} spend {} of the {app} token (contract {contract})",
                short(&field(m, "spender")),
                if is_unlimited(value) { "an unlimited amount".into() } else { format!("{value} units") }
            )
        }
        "PermitSingle" | "PermitBatch" => {
            warnings.push("a Permit2 signature lets someone take tokens later without another approval".into());
            format!(
                "give {} permission to spend tokens via Permit2 ({})",
                short(&field(m, "spender")),
                field(m, "details")
            )
        }
        "PermitTransferFrom" | "PermitBatchTransferFrom" | "PermitWitnessTransferFrom" => {
            warnings.push("this signature can move tokens out of the wallet".into());
            format!(
                "let {} transfer tokens out of the wallet via Permit2 ({})",
                short(&field(m, "spender")),
                field(m, "permitted")
            )
        }
        "TransferWithAuthorization" | "ReceiveWithAuthorization" => {
            format!("pay {} units of {app} to {}", field(m, "value"), short(&field(m, "to")))
        }
        "OrderComponents" | "Order" | "BulkOrder" => {
            warnings.push("a marketplace order can sell or transfer your NFTs/tokens; check the price".into());
            format!("sign a marketplace order for {app}")
        }
        other => {
            warnings.push("unrecognised signature type; only approve if you trust this site".into());
            format!(
                "sign a \"{other}\" message for {app}{}",
                if contract.is_empty() { String::new() } else { format!(" (contract {contract})") }
            )
        }
    };
    Ok((what, warnings))
}

/// What a `personal_sign` message is. Sign-in messages for a different
/// site than the one asking are refused (a phishing pattern).
pub fn describe_message(bytes: &[u8], origin_host: &str) -> Result<String> {
    let Ok(text) = std::str::from_utf8(bytes) else {
        bail!("refusing to sign binary data that can't be shown as text");
    };
    if let Some(first) = text.lines().next()
        && let Some(domain) = first.strip_suffix(" wants you to sign in with your Ethereum account:")
    {
        let domain = domain.trim().split("://").last().unwrap_or(domain).split(':').next().unwrap_or(domain);
        if !domain.eq_ignore_ascii_case(origin_host) {
            bail!(
                "this sign-in message is for {domain}, but the page asking is {origin_host}; refusing (possible phishing)"
            );
        }
        return Ok(format!("sign in to {domain} with the wallet"));
    }
    let shown: String = text.chars().take(200).collect();
    Ok(format!(
        "sign the message \"{}\"{}",
        shown.replace('\n', " "),
        if text.chars().count() > 200 { "…" } else { "" }
    ))
}

/// The EIP-712 data for an x402 payment (EIP-3009 TransferWithAuthorization).
#[allow(clippy::too_many_arguments)]
pub fn transfer_authorization(
    token_name: &str,
    token_version: &str,
    chain_id: u64,
    token: Address,
    from: Address,
    to: Address,
    value: U256,
    valid_after: u64,
    valid_before: u64,
    nonce: B256,
) -> Result<TypedData> {
    let v = json!({
        "types": {
            "EIP712Domain": [
                { "name": "name", "type": "string" }, { "name": "version", "type": "string" },
                { "name": "chainId", "type": "uint256" }, { "name": "verifyingContract", "type": "address" }
            ],
            "TransferWithAuthorization": [
                { "name": "from", "type": "address" }, { "name": "to", "type": "address" },
                { "name": "value", "type": "uint256" }, { "name": "validAfter", "type": "uint256" },
                { "name": "validBefore", "type": "uint256" }, { "name": "nonce", "type": "bytes32" }
            ]
        },
        "primaryType": "TransferWithAuthorization",
        "domain": { "name": token_name, "version": token_version, "chainId": chain_id, "verifyingContract": token },
        "message": {
            "from": from, "to": to, "value": value.to_string(),
            "validAfter": valid_after.to_string(), "validBefore": valid_before.to_string(), "nonce": nonce
        }
    });
    serde_json::from_value(v).context("building the payment authorization")
}

/// Parse an amount like "1.5" of a token with `decimals` into base units.
pub fn amount(s: &str, decimals: u8) -> Result<U256> {
    parse_units(s, decimals)
}

pub fn keccak(b: &[u8]) -> B256 {
    keccak256(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy::eips::eip2718::Decodable2718;
    use alloy::signers::Signature;

    const ANVIL0: &str = "ac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80";

    fn wallet() -> EvmWallet {
        let k: [u8; 32] = unhex(ANVIL0).unwrap().try_into().unwrap();
        EvmWallet::new(&k).unwrap()
    }

    #[test]
    fn signed_transaction_decodes_and_recovers_to_our_address() {
        let w = wallet();
        let tx = TxEip1559 {
            chain_id: 8453,
            nonce: 3,
            gas_limit: 21_000,
            max_fee_per_gas: 2_000_000_000,
            max_priority_fee_per_gas: 1_000_000,
            to: TxKind::Call(addr("0x000000000000000000000000000000000000dEaD").unwrap()),
            value: U256::from(1_000u64),
            access_list: Default::default(),
            input: Default::default(),
        };
        let (raw, hash) = w.sign_tx(tx).unwrap();
        let env = TxEnvelope::decode_2718(&mut unhex(&raw).unwrap().as_slice()).unwrap();
        let signed = env.as_eip1559().expect("an EIP-1559 transaction");
        let signer = signed.signature().recover_address_from_prehash(&signed.tx().signature_hash()).unwrap();
        assert_eq!(signer, w.address());
        assert_eq!(signed.tx().chain_id, 8453);
        assert_eq!(format!("{:#x}", env.tx_hash()), hash);
    }

    #[test]
    fn x402_authorization_signature_recovers() {
        let w = wallet();
        let td = transfer_authorization(
            "USDC",
            "2",
            8453,
            addr("0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913").unwrap(),
            w.address(),
            addr("0x209693Bc6afc0C5328bA36FaF03C514EF312287C").unwrap(),
            U256::from(10_000u64),
            0,
            1_900_000_000,
            B256::repeat_byte(7),
        )
        .unwrap();
        let sig_hex = w.sign_typed(&td).unwrap();
        let bytes = unhex(&sig_hex).unwrap();
        assert_eq!(bytes.len(), 65);
        assert!(bytes[64] == 27 || bytes[64] == 28, "v must be 27/28 for EIP-3009");
        let sig = Signature::from_raw(&bytes).unwrap();
        let hash = td.eip712_signing_hash().unwrap();
        assert_eq!(sig.recover_address_from_prehash(&hash).unwrap(), w.address());
    }

    #[test]
    fn calls_are_described_with_warnings() {
        let token = addr("0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913").ok();
        let spender = addr("0x1111111111111111111111111111111111111111").unwrap();
        let mut approve = vec![0x09, 0x5e, 0xa7, 0xb3];
        approve.extend([0u8; 12]);
        approve.extend(spender.as_slice());
        approve.extend(U256::MAX.to_be_bytes::<32>());
        let (what, warn) = describe_call(token, U256::ZERO, &approve, "ETH");
        assert!(what.contains("unlimited") && warn[0].contains("UNLIMITED"), "{what} {warn:?}");

        let mut nft = vec![0xa2, 0x2c, 0xb4, 0x65];
        nft.extend([0u8; 12]);
        nft.extend(spender.as_slice());
        nft.extend(U256::from(1u8).to_be_bytes::<32>());
        let (what, warn) = describe_call(token, U256::ZERO, &nft, "ETH");
        assert!(what.contains("ALL your NFTs") && !warn.is_empty());

        let (what, warn) = describe_call(token, U256::from(10u64).pow(U256::from(17u8)), &[], "ETH");
        assert_eq!((what.as_str(), warn.len()), ("send 0.1 ETH to 0x8335…2913", 0));
    }

    #[test]
    fn sign_in_messages_must_match_the_site() {
        let siwe = b"app.example wants you to sign in with your Ethereum account:\n0xabc\n\nURI: https://app.example";
        assert_eq!(describe_message(siwe, "app.example").unwrap(), "sign in to app.example with the wallet");
        assert!(describe_message(siwe, "app-example.evil").unwrap_err().to_string().contains("phishing"));
        assert!(describe_message(&[0xff, 0x00, 0x13], "x").is_err());
    }

    #[test]
    fn typed_data_on_the_wrong_chain_is_refused() {
        let td = transfer_authorization(
            "USDC",
            "2",
            1,
            Address::ZERO,
            Address::ZERO,
            Address::ZERO,
            U256::ZERO,
            0,
            0,
            B256::ZERO,
        )
        .unwrap();
        assert!(describe_typed(&td, 8453).is_err());
        assert!(describe_typed(&td, 1).unwrap().0.starts_with("pay 0 units of USDC"));
    }
}
