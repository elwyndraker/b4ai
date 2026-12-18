//! Solana wallets: keys, token accounts, building/parsing/signing
//! transactions, simulation, and plain-English descriptions.
//!
//! Written against the transaction format directly (no Solana SDK): a
//! transaction is a list of signatures followed by a message; the message
//! (legacy or v0) lists accounts, a recent blockhash and instructions.

use std::collections::HashMap;

use alloy::primitives::U256;
use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use curve25519_dalek::edwards::CompressedEdwardsY;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::fmt_units;
use crate::networks::Network;
use crate::rpc::Rpc;

pub type Pubkey = [u8; 32];

pub const SYSTEM_PROGRAM: &str = "11111111111111111111111111111111";
pub const TOKEN_PROGRAM: &str = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
pub const TOKEN_2022_PROGRAM: &str = "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb";
pub const ATA_PROGRAM: &str = "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL";
pub const COMPUTE_BUDGET_PROGRAM: &str = "ComputeBudget111111111111111111111111111111";
const MEMO_PROGRAMS: [&str; 2] =
    ["MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr", "Memo1UhkJRfHyvLMcVucJwxXeuD728EqVDDwQDxFMNo"];

pub fn pk(s: &str) -> Result<Pubkey> {
    let v = bs58::decode(s.trim()).into_vec().map_err(|_| anyhow!("'{s}' is not a Solana address"))?;
    v.try_into().map_err(|_| anyhow!("'{s}' is not a Solana address"))
}

pub fn b58(k: &[u8]) -> String {
    bs58::encode(k).into_string()
}

pub fn address_of(seed: &[u8; 32]) -> String {
    b58(SigningKey::from_bytes(seed).verifying_key().as_bytes())
}

pub struct SolWallet {
    key: SigningKey,
}

impl SolWallet {
    pub fn new(seed: &[u8; 32]) -> Self {
        Self { key: SigningKey::from_bytes(seed) }
    }

    pub fn pubkey(&self) -> Pubkey {
        *self.key.verifying_key().as_bytes()
    }

    pub fn address(&self) -> String {
        b58(&self.pubkey())
    }

    pub fn sign(&self, msg: &[u8]) -> [u8; 64] {
        self.key.sign(msg).to_bytes()
    }

    /// Add our signature to a (partly signed) transaction.
    pub fn sign_transaction(&self, tx: &[u8]) -> Result<Vec<u8>> {
        let parsed = parse_tx(tx)?;
        let me = self.pubkey();
        let slot = parsed.keys[..parsed.header[0] as usize]
            .iter()
            .position(|k| *k == me)
            .context("this transaction doesn't ask the agent's wallet to sign it")?;
        let sig = self.sign(&tx[parsed.message_offset..]);
        let mut out = tx.to_vec();
        let at = parsed.signatures_offset + slot * 64;
        out[at..at + 64].copy_from_slice(&sig);
        Ok(out)
    }
}

/// Program-derived address: the first bump (255 down) whose hash is not a
/// valid curve point.
pub fn find_program_address(seeds: &[&[u8]], program: &Pubkey) -> Result<(Pubkey, u8)> {
    for bump in (0..=255u8).rev() {
        let mut h = Sha256::new();
        for s in seeds {
            h.update(s);
        }
        h.update([bump]);
        h.update(program);
        h.update(b"ProgramDerivedAddress");
        let candidate: Pubkey = h.finalize().into();
        if CompressedEdwardsY(candidate).decompress().is_none() {
            return Ok((candidate, bump));
        }
    }
    bail!("no program address found")
}

/// The associated token account of `owner` for `mint`.
pub fn ata(owner: &Pubkey, mint: &Pubkey, token_program: &Pubkey) -> Result<Pubkey> {
    Ok(find_program_address(&[owner, token_program, mint], &pk(ATA_PROGRAM)?)?.0)
}

#[derive(Clone, Debug)]
pub struct Meta {
    pub key: Pubkey,
    pub signer: bool,
    pub writable: bool,
}

#[derive(Clone, Debug)]
pub struct Instruction {
    pub program: Pubkey,
    pub accounts: Vec<Meta>,
    pub data: Vec<u8>,
}

fn shortvec(n: usize, out: &mut Vec<u8>) {
    let mut n = n;
    loop {
        let mut b = (n & 0x7f) as u8;
        n >>= 7;
        if n != 0 {
            b |= 0x80;
        }
        out.push(b);
        if n == 0 {
            break;
        }
    }
}

fn read_shortvec(b: &[u8], at: &mut usize) -> Result<usize> {
    let mut n = 0usize;
    for shift in [0, 7, 14] {
        let byte = *b.get(*at).context("truncated transaction")?;
        *at += 1;
        n |= ((byte & 0x7f) as usize) << shift;
        if byte & 0x80 == 0 {
            return Ok(n);
        }
    }
    bail!("bad length in transaction")
}

/// Compile instructions into a message. Returns (message bytes, signer keys in order).
pub fn compile(payer: &Pubkey, ixs: &[Instruction], blockhash: &Pubkey, v0: bool) -> Result<(Vec<u8>, Vec<Pubkey>)> {
    let mut order: Vec<Pubkey> = vec![*payer];
    let mut flags: HashMap<Pubkey, (bool, bool)> = HashMap::from([(*payer, (true, true))]);
    let mut note = |k: Pubkey, s: bool, w: bool, order: &mut Vec<Pubkey>| {
        let e = flags.entry(k).or_insert_with(|| {
            order.push(k);
            (false, false)
        });
        e.0 |= s;
        e.1 |= w;
    };
    for ix in ixs {
        for m in &ix.accounts {
            note(m.key, m.signer, m.writable, &mut order);
        }
        note(ix.program, false, false, &mut order);
    }
    let group = |s: bool, w: bool| order.iter().filter(|k| flags[*k] == (s, w)).copied().collect::<Vec<_>>();
    let keys: Vec<Pubkey> = [group(true, true), group(true, false), group(false, true), group(false, false)].concat();
    let index = |k: &Pubkey| keys.iter().position(|x| x == k).expect("key listed") as u8;
    let signers = group(true, true).len() + group(true, false).len();

    let mut m = vec![];
    if v0 {
        m.push(0x80);
    }
    m.extend([signers as u8, group(true, false).len() as u8, group(false, false).len() as u8]);
    shortvec(keys.len(), &mut m);
    for k in &keys {
        m.extend(k);
    }
    m.extend(blockhash);
    shortvec(ixs.len(), &mut m);
    for ix in ixs {
        m.push(index(&ix.program));
        shortvec(ix.accounts.len(), &mut m);
        m.extend(ix.accounts.iter().map(|a| index(&a.key)));
        shortvec(ix.data.len(), &mut m);
        m.extend(&ix.data);
    }
    if v0 {
        shortvec(0, &mut m); // no address lookup tables
    }
    Ok((m, keys[..signers].to_vec()))
}

/// A transaction with empty signatures in front of `message`.
pub fn unsigned_tx(message: &[u8], signers: usize) -> Vec<u8> {
    let mut tx = vec![];
    shortvec(signers, &mut tx);
    tx.extend(std::iter::repeat_n(0u8, 64 * signers));
    tx.extend(message);
    tx
}

#[derive(Debug)]
pub struct ParsedTx {
    pub signatures_offset: usize,
    pub message_offset: usize,
    pub version: Option<u8>,
    pub header: [u8; 3],
    pub keys: Vec<Pubkey>,
    pub instructions: Vec<(u8, Vec<u8>, Vec<u8>)>,
    /// v0 transactions can load extra accounts from lookup tables.
    pub lookup_tables: usize,
}

pub fn parse_tx(b: &[u8]) -> Result<ParsedTx> {
    let mut at = 0;
    let nsig = read_shortvec(b, &mut at)?;
    let signatures_offset = at;
    at += 64 * nsig;
    let message_offset = at;
    let first = *b.get(at).context("empty message")?;
    let version = if first & 0x80 != 0 {
        at += 1;
        Some(first & 0x7f)
    } else {
        None
    };
    anyhow::ensure!(version.is_none() || version == Some(0), "unsupported transaction version");
    let header: [u8; 3] = b.get(at..at + 3).context("truncated transaction")?.try_into()?;
    at += 3;
    let nkeys = read_shortvec(b, &mut at)?;
    let mut keys = vec![];
    for _ in 0..nkeys {
        keys.push(b.get(at..at + 32).context("truncated transaction")?.try_into()?);
        at += 32;
    }
    at += 32; // blockhash
    let nix = read_shortvec(b, &mut at)?;
    let mut instructions = vec![];
    for _ in 0..nix {
        let program = *b.get(at).context("truncated transaction")?;
        at += 1;
        let na = read_shortvec(b, &mut at)?;
        let accounts = b.get(at..at + na).context("truncated transaction")?.to_vec();
        at += na;
        let nd = read_shortvec(b, &mut at)?;
        let data = b.get(at..at + nd).context("truncated transaction")?.to_vec();
        at += nd;
        instructions.push((program, accounts, data));
    }
    let lookup_tables = if version.is_some() { read_shortvec(b, &mut at)? } else { 0 };
    anyhow::ensure!(nsig == header[0] as usize, "signature count doesn't match the message");
    Ok(ParsedTx { signatures_offset, message_offset, version, header, keys, instructions, lookup_tables })
}

fn u64_le(d: &[u8], at: usize) -> u64 {
    d.get(at..at + 8).map(|b| u64::from_le_bytes(b.try_into().unwrap())).unwrap_or(0)
}

/// Plain-English description of a transaction, with warnings.
pub fn describe(tx: &ParsedTx, me: &Pubkey, usdc: &str) -> (String, Vec<String>) {
    let name = |i: u8| -> String {
        match tx.keys.get(i as usize) {
            Some(k) if k == me => "the agent's wallet".into(),
            Some(k) => crate::evm::short(&b58(k)),
            None => "an account from a lookup table".into(),
        }
    };
    let mut parts = vec![];
    let mut warnings = vec![];
    let mut unknown = vec![];
    for (p, accts, data) in &tx.instructions {
        let program = tx.keys.get(*p as usize).map(|k| b58(k)).unwrap_or_default();
        let acct = |i: usize| accts.get(i).map(|&a| name(a)).unwrap_or_default();
        match program.as_str() {
            SYSTEM_PROGRAM if data.len() >= 12 && data[..4] == [2, 0, 0, 0] => {
                parts.push(format!(
                    "send {} SOL from {} to {}",
                    fmt_units(U256::from(u64_le(data, 4)), 9),
                    acct(0),
                    acct(1)
                ));
            }
            SYSTEM_PROGRAM => parts.push("a system instruction".into()),
            TOKEN_PROGRAM | TOKEN_2022_PROGRAM => match data.first() {
                Some(3) => {
                    parts.push(format!("transfer {} token units from {} to {}", u64_le(data, 1), acct(0), acct(1)))
                }
                Some(12) => {
                    let mint = accts.get(1).and_then(|&i| tx.keys.get(i as usize)).map(|k| b58(k)).unwrap_or_default();
                    let token =
                        if mint == usdc { "USDC".to_string() } else { format!("token {}", crate::evm::short(&mint)) };
                    let decimals = data.get(9).copied().unwrap_or(0);
                    parts.push(format!(
                        "transfer {} {token} from {} to {}",
                        fmt_units(U256::from(u64_le(data, 1)), decimals),
                        acct(0),
                        acct(2)
                    ));
                }
                Some(4) | Some(13) => {
                    warnings.push(format!("gives {} permission to spend tokens from the wallet", acct(1)));
                    parts.push(format!("let {} spend {} token units", acct(1), u64_le(data, 1)));
                }
                Some(6) => {
                    warnings.push("CHANGES WHO OWNS a token account; a common way scams take wallets over".into());
                    parts.push("change the authority of a token account".into());
                }
                Some(9) => parts.push(format!("close token account {}", acct(0))),
                _ => parts.push("a token instruction".into()),
            },
            COMPUTE_BUDGET_PROGRAM => {}
            ATA_PROGRAM => parts.push("create a token account".into()),
            p if MEMO_PROGRAMS.contains(&p) => {
                parts.push(format!("add the note \"{}\"", String::from_utf8_lossy(data)))
            }
            other => unknown.push(crate::evm::short(other)),
        }
    }
    if !unknown.is_empty() {
        parts.push(format!("run program{} {}", if unknown.len() > 1 { "s" } else { "" }, unknown.join(", ")));
    }
    if tx.lookup_tables > 0 {
        warnings.push("uses lookup tables, so not every account involved can be shown".into());
    }
    if tx.keys.first() == Some(me) {
        parts.push("pay the network fee".into());
    }
    (if parts.is_empty() { "an empty transaction".into() } else { parts.join(", then ") }, warnings)
}

pub struct Chain<'a> {
    pub net: &'a Network,
    pub rpc: Rpc,
}

#[derive(Clone, Debug, Default)]
pub struct Simulation {
    pub ran: bool,
    pub fails: Option<String>,
    pub changes: Vec<crate::evm::Change>,
}

impl<'a> Chain<'a> {
    pub fn new(http: reqwest::Client, net: &'a Network) -> Self {
        Self { net, rpc: Rpc::new(http, &net.rpc) }
    }

    pub async fn balance(&self, who: &Pubkey) -> Result<u64> {
        let r = self.rpc.call("getBalance", json!([b58(who), { "commitment": "confirmed" }])).await?;
        r["value"].as_u64().context("bad balance")
    }

    /// Token balance in base units, summed over the owner's accounts for `mint`.
    pub async fn token_balance(&self, owner: &Pubkey, mint: &str) -> Result<u64> {
        let r = self
            .rpc
            .call(
                "getTokenAccountsByOwner",
                json!([b58(owner), { "mint": mint }, { "encoding": "jsonParsed", "commitment": "confirmed" }]),
            )
            .await?;
        Ok(r["value"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| {
                a["account"]["data"]["parsed"]["info"]["tokenAmount"]["amount"].as_str()?.parse::<u64>().ok()
            })
            .sum())
    }

    pub async fn blockhash(&self) -> Result<Pubkey> {
        let r = self.rpc.call("getLatestBlockhash", json!([{ "commitment": "confirmed" }])).await?;
        pk(r["value"]["blockhash"].as_str().context("no blockhash")?)
    }

    /// Mint's token program and decimals.
    pub async fn mint_info(&self, mint: &str) -> Result<(Pubkey, u8)> {
        let r = self.rpc.call("getAccountInfo", json!([mint, { "encoding": "jsonParsed" }])).await?;
        let v = &r["value"];
        anyhow::ensure!(!v.is_null(), "token {mint} not found on {}", self.net.key);
        Ok((
            pk(v["owner"].as_str().context("no owner")?)?,
            v["data"]["parsed"]["info"]["decimals"].as_u64().unwrap_or(0) as u8,
        ))
    }

    pub async fn account_exists(&self, key: &Pubkey) -> Result<bool> {
        let r = self.rpc.call("getAccountInfo", json!([b58(key), { "encoding": "base64" }])).await?;
        Ok(!r["value"].is_null())
    }

    pub async fn send(&self, tx: &[u8]) -> Result<String> {
        let r = self
            .rpc
            .call(
                "sendTransaction",
                json!([B64.encode(tx), { "encoding": "base64", "preflightCommitment": "confirmed" }]),
            )
            .await?;
        Ok(r.as_str().unwrap_or_default().to_string())
    }

    /// Wait (up to a minute) for confirmation. `Some(true)` = succeeded.
    pub async fn wait(&self, signature: &str) -> Option<bool> {
        for _ in 0..30 {
            if let Ok(r) = self.rpc.call("getSignatureStatuses", json!([[signature]])).await {
                let s = &r["value"][0];
                if !s.is_null()
                    && s["confirmationStatus"].as_str().is_some_and(|c| c == "confirmed" || c == "finalized")
                {
                    return Some(s["err"].is_null());
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
        None
    }

    /// Instructions for sending SOL or a token (creating the recipient's
    /// token account if needed).
    pub async fn transfer_ixs(
        &self,
        from: &Pubkey,
        to: &Pubkey,
        amount: u64,
        mint: Option<&str>,
    ) -> Result<Vec<Instruction>> {
        let Some(mint) = mint else {
            let mut data = vec![2, 0, 0, 0];
            data.extend(amount.to_le_bytes());
            return Ok(vec![Instruction {
                program: pk(SYSTEM_PROGRAM)?,
                accounts: vec![
                    Meta { key: *from, signer: true, writable: true },
                    Meta { key: *to, signer: false, writable: true },
                ],
                data,
            }]);
        };
        let (token_program, decimals) = self.mint_info(mint).await?;
        let mint_key = pk(mint)?;
        let src = ata(from, &mint_key, &token_program)?;
        let dst = ata(to, &mint_key, &token_program)?;
        let mut ixs = vec![];
        if !self.account_exists(&dst).await? {
            ixs.push(Instruction {
                program: pk(ATA_PROGRAM)?,
                accounts: vec![
                    Meta { key: *from, signer: true, writable: true },
                    Meta { key: dst, signer: false, writable: true },
                    Meta { key: *to, signer: false, writable: false },
                    Meta { key: mint_key, signer: false, writable: false },
                    Meta { key: pk(SYSTEM_PROGRAM)?, signer: false, writable: false },
                    Meta { key: token_program, signer: false, writable: false },
                ],
                data: vec![1], // CreateIdempotent
            });
        }
        ixs.push(transfer_checked(&src, &mint_key, &dst, from, amount, decimals, &token_program));
        Ok(ixs)
    }

    /// Simulate a transaction and report how the wallet's SOL and token
    /// balances would change.
    pub async fn simulate(&self, tx: &[u8], me: &Pubkey) -> Simulation {
        let mut sim = Simulation::default();
        let mut watch: Vec<(String, String, u8)> = vec![(b58(me), "SOL".into(), 9)];
        for program in [TOKEN_PROGRAM, TOKEN_2022_PROGRAM] {
            if let Ok(r) = self
                .rpc
                .call(
                    "getTokenAccountsByOwner",
                    json!([b58(me), { "programId": program }, { "encoding": "jsonParsed" }]),
                )
                .await
            {
                for a in r["value"].as_array().into_iter().flatten().take(20) {
                    let info = &a["account"]["data"]["parsed"]["info"];
                    let mint = info["mint"].as_str().unwrap_or_default();
                    let label = if mint == self.net.usdc {
                        "USDC".to_string()
                    } else {
                        format!("token {}", crate::evm::short(mint))
                    };
                    let dec = info["tokenAmount"]["decimals"].as_u64().unwrap_or(0) as u8;
                    watch.push((a["pubkey"].as_str().unwrap_or_default().to_string(), label, dec));
                }
            }
        }
        let addresses: Vec<&str> = watch.iter().map(|w| w.0.as_str()).collect();
        let before = self.rpc.call("getMultipleAccounts", json!([addresses, { "encoding": "base64" }])).await;
        let config = json!({ "encoding": "base64", "sigVerify": false, "replaceRecentBlockhash": true, "commitment": "confirmed",
                             "accounts": { "encoding": "base64", "addresses": addresses } });
        let Ok(after) = self.rpc.call("simulateTransaction", json!([B64.encode(tx), config])).await else { return sim };
        sim.ran = true;
        let v = &after["value"];
        if !v["err"].is_null() {
            let log = v["logs"]
                .as_array()
                .and_then(|l| l.iter().rev().find_map(|x| x.as_str().filter(|s| s.contains("rror"))))
                .unwrap_or("");
            sim.fails = Some(format!("{} {log}", v["err"]).trim().to_string());
            return sim;
        }
        let Ok(before) = before else { return sim };
        for (i, (_, label, dec)) in watch.iter().enumerate() {
            let amount = |acc: &Value, is_sol: bool| -> u64 {
                if acc.is_null() {
                    return 0;
                }
                if is_sol {
                    return acc["lamports"].as_u64().unwrap_or(0);
                }
                let data = acc["data"][0].as_str().and_then(|d| B64.decode(d).ok()).unwrap_or_default();
                u64_le(&data, 64)
            };
            let (b, a) = (amount(&before["value"][i], i == 0), amount(&v["accounts"][i], i == 0));
            if a != b {
                let (incoming, diff) = if a > b { (true, a - b) } else { (false, b - a) };
                sim.changes.push(crate::evm::Change {
                    token: label.clone(),
                    amount: fmt_units(U256::from(diff), *dec),
                    incoming,
                });
            }
        }
        sim
    }
}

pub fn transfer_checked(
    src: &Pubkey,
    mint: &Pubkey,
    dst: &Pubkey,
    owner: &Pubkey,
    amount: u64,
    decimals: u8,
    token_program: &Pubkey,
) -> Instruction {
    let mut data = vec![12];
    data.extend(amount.to_le_bytes());
    data.push(decimals);
    Instruction {
        program: *token_program,
        accounts: vec![
            Meta { key: *src, signer: false, writable: true },
            Meta { key: *mint, signer: false, writable: false },
            Meta { key: *dst, signer: false, writable: true },
            Meta { key: *owner, signer: true, writable: false },
        ],
        data,
    }
}

pub fn compute_budget(limit: u32, micro_lamports: u64) -> Result<Vec<Instruction>> {
    let program = pk(COMPUTE_BUDGET_PROGRAM)?;
    let mut lim = vec![2];
    lim.extend(limit.to_le_bytes());
    let mut price = vec![3];
    price.extend(micro_lamports.to_le_bytes());
    Ok(vec![
        Instruction { program, accounts: vec![], data: lim },
        Instruction { program, accounts: vec![], data: price },
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};

    #[test]
    fn known_associated_token_account() {
        // Checked on Solana mainnet: this USDC account exists and is owned by
        // that address (getTokenAccountsByOwner / getAccountInfo, 2026-11-30).
        let owner = pk("9WzDXwBbmkg8ZTbNMqUxvQRAyrZzDsGYdLVL9zYtAWWM").unwrap();
        let usdc = pk("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v").unwrap();
        let a = ata(&owner, &usdc, &pk(TOKEN_PROGRAM).unwrap()).unwrap();
        assert_eq!(b58(&a), "FGETo8T8wMcN2wCjav8VK6eh3dLk63evNDPxzLSJra8B");
    }

    #[test]
    fn build_parse_sign_roundtrip() {
        let w = SolWallet::new(&[9u8; 32]);
        let to = pk("9WzDXwBbmkg8ZTbNMqUxvQRAyrZzDsGYdLVL9zYtAWWM").unwrap();
        let mut data = vec![2, 0, 0, 0];
        data.extend(1_500_000_000u64.to_le_bytes());
        let ix = Instruction {
            program: pk(SYSTEM_PROGRAM).unwrap(),
            accounts: vec![
                Meta { key: w.pubkey(), signer: true, writable: true },
                Meta { key: to, signer: false, writable: true },
            ],
            data,
        };
        for v0 in [false, true] {
            let (msg, signers) = compile(&w.pubkey(), std::slice::from_ref(&ix), &[3u8; 32], v0).unwrap();
            assert_eq!(signers, vec![w.pubkey()]);
            let signed = w.sign_transaction(&unsigned_tx(&msg, 1)).unwrap();
            let parsed = parse_tx(&signed).unwrap();
            assert_eq!(parsed.version, if v0 { Some(0) } else { None });
            assert_eq!(parsed.keys.len(), 3);
            let sig = Signature::from_bytes(signed[1..65].try_into().unwrap());
            VerifyingKey::from_bytes(&w.pubkey()).unwrap().verify(&signed[parsed.message_offset..], &sig).unwrap();
            let (what, warn) = describe(&parsed, &w.pubkey(), "");
            assert_eq!(what, "send 1.5 SOL from the agent's wallet to 9WzDXw…AWWM, then pay the network fee");
            assert!(warn.is_empty());
        }
    }

    #[test]
    fn signer_order_with_separate_fee_payer() {
        let payer = [1u8; 32];
        let owner = SolWallet::new(&[2u8; 32]);
        let ix = transfer_checked(
            &[3u8; 32],
            &[4u8; 32],
            &[5u8; 32],
            &owner.pubkey(),
            10_000,
            6,
            &pk(TOKEN_PROGRAM).unwrap(),
        );
        let (msg, signers) = compile(&payer, &[ix], &[0u8; 32], true).unwrap();
        assert_eq!(signers, vec![payer, owner.pubkey()]);
        // We sign our slot (the second) and leave the fee payer's empty.
        let signed = owner.sign_transaction(&unsigned_tx(&msg, 2)).unwrap();
        assert_eq!(&signed[1..65], &[0u8; 64]);
        assert_ne!(&signed[65..129], &[0u8; 64]);
        let parsed = parse_tx(&signed).unwrap();
        assert_eq!(parsed.header, [2, 1, 2]);
    }

    #[test]
    fn dangerous_token_instructions_are_flagged() {
        let me = [7u8; 32];
        let ix = Instruction {
            program: pk(TOKEN_PROGRAM).unwrap(),
            accounts: vec![
                Meta { key: [8u8; 32], signer: false, writable: true },
                Meta { key: me, signer: true, writable: false },
            ],
            data: vec![6, 2, 1],
        };
        let (msg, _) = compile(&me, &[ix], &[0u8; 32], false).unwrap();
        let (_, warn) = describe(&parse_tx(&unsigned_tx(&msg, 1)).unwrap(), &me, "");
        assert!(warn[0].contains("CHANGES WHO OWNS"));
    }

    #[test]
    fn refuses_to_sign_when_not_a_signer() {
        let w = SolWallet::new(&[9u8; 32]);
        let other = [1u8; 32];
        let (msg, _) = compile(&other, &[], &[0u8; 32], false).unwrap();
        assert!(w.sign_transaction(&unsigned_tx(&msg, 1)).is_err());
    }
}
