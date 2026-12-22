//! The agent's wallet service: what the agent and web3 apps can ask for,
//! and the checks in front of every signature.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use alloy::primitives::{B256, U256};
use alloy_dyn_abi::TypedData;
use anyhow::{Context, Result, anyhow, bail};
use b4ai_core::{BoxFuture, PaidHeader, PaymentRequired, WalletProvider};
use b4ai_guard::{ApprovalRequest, Approver, AuditLog, Category, Decision, WalletPolicy, host_of};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::evm::{self, EvmWallet, short};
use crate::keystore::{self, Keystore, WalletFile};
use crate::limits::{Ledger, Verdict};
use crate::networks::{self, Family, Network, USDC_DECIMALS};
use crate::scam::ScamLists;
use crate::solana::{self, SolWallet};
use crate::{fmt_units, parse_units, x402};

const PROVIDER_JS: &str = include_str!("provider.js");

const EVM_READ_METHODS: &[&str] = &[
    "eth_blockNumber",
    "eth_call",
    "eth_estimateGas",
    "eth_gasPrice",
    "eth_getBalance",
    "eth_getBlockByNumber",
    "eth_getBlockByHash",
    "eth_getCode",
    "eth_getLogs",
    "eth_getStorageAt",
    "eth_getTransactionByHash",
    "eth_getTransactionReceipt",
    "eth_getTransactionCount",
    "eth_maxPriorityFeePerGas",
    "eth_feeHistory",
    "eth_syncing",
    "net_listening",
];

/// An error for web3 apps, with an EIP-1193 code.
struct AppError {
    code: i64,
    message: String,
}

impl AppError {
    fn new(code: i64, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
}

impl From<anyhow::Error> for AppError {
    fn from(e: anyhow::Error) -> Self {
        let message = format!("{e:#}");
        // "not allowed" / refusals look like a user rejection to the app.
        let code = if message.starts_with("not allowed") || message.starts_with("refused") { 4001 } else { -32603 };
        Self { code, message }
    }
}

pub struct AgentWallet {
    pub policy: WalletPolicy,
    keystore: Keystore,
    approver: Arc<dyn Approver>,
    audit: Option<Arc<AuditLog>>,
    http: reqwest::Client,
    ledger: Ledger,
    scams: tokio::sync::OnceCell<ScamLists>,
    secrets: Mutex<HashMap<String, Zeroizing<[u8; 32]>>>,
    passphrase: tokio::sync::Mutex<Option<Zeroizing<String>>>,
    connected: Mutex<HashMap<String, HashSet<Family>>>,
    site_chain: Mutex<HashMap<String, String>>,
    uuid: String,
}

impl AgentWallet {
    /// `approver` must reach a real person: wallet actions are never
    /// approved automatically (except small x402 payments within limits).
    pub fn new(
        policy: WalletPolicy,
        keystore: Keystore,
        approver: Arc<dyn Approver>,
        audit: Option<Arc<AuditLog>>,
    ) -> Result<Self> {
        let http = reqwest::Client::builder().user_agent(concat!("b4ai-wallet/", env!("CARGO_PKG_VERSION"))).build()?;
        let ledger = Ledger::open(keystore.dir().join("spending.json"));
        let mut id = [0u8; 16];
        getrandom::fill(&mut id).map_err(|e| anyhow!("no randomness: {e}"))?;
        let h: String = id.iter().map(|b| format!("{b:02x}")).collect();
        let uuid = format!("{}-{}-4{}-a{}-{}", &h[..8], &h[8..12], &h[13..16], &h[17..20], &h[20..32]);
        Ok(Self {
            policy,
            keystore,
            approver,
            audit,
            http,
            ledger,
            scams: Default::default(),
            secrets: Default::default(),
            passphrase: Default::default(),
            connected: Default::default(),
            site_chain: Default::default(),
            uuid,
        })
    }

    /// Use these scam lists instead of downloading them (tests, offline use).
    pub fn set_scam_lists(&self, lists: ScamLists) {
        let _ = self.scams.set(lists);
    }

    /// Start loading scam lists in the background.
    pub fn preload(self: &Arc<Self>) {
        let me = self.clone();
        tokio::spawn(async move {
            me.scams().await;
        });
    }

    async fn scams(&self) -> &ScamLists {
        self.scams.get_or_init(|| ScamLists::load(&self.http)).await
    }

    fn log(&self, action: &str, site: &str, outcome: &str, detail: &str) {
        if let Some(a) = &self.audit {
            let _ = a.record(&format!("wallet: {action}"), site, outcome, detail);
        }
    }

    async fn ask(&self, summary: String, site: &str, categories: Vec<Category>) -> Result<()> {
        let req = ApprovalRequest { summary: summary.clone(), site: site.to_string(), categories };
        match self.approver.approve(&req).await {
            Decision::Approved => Ok(()),
            Decision::Denied => bail!("not allowed: the user said no to: {summary}"),
            Decision::Unavailable => bail!(
                "not allowed: wallet actions always need a person's approval, and there is no way to ask one \
                 (set up approvals: an MCP client that can ask, or --approve-cmd)"
            ),
        }
    }

    fn agent_file(&self, family: Family) -> Result<WalletFile> {
        self.keystore.agent_wallet(family).with_context(|| {
            format!(
                "there is no {} wallet for the agent; create one with `b4ai wallet new --type {}`",
                family.name(),
                family.name()
            )
        })
    }

    /// The agent's key for `family`, unlocked (passphrase asked once per run).
    async fn secret(&self, family: Family) -> Result<Zeroizing<[u8; 32]>> {
        let file = self.agent_file(family)?;
        if let Some(s) = self.secrets.lock().unwrap().get(&file.name) {
            return Ok(s.clone());
        }
        let pass = {
            let mut p = self.passphrase.lock().await;
            if p.is_none() {
                *p = Some(
                    tokio::task::spawn_blocking(|| keystore::passphrase("Agent wallet passphrase: "))
                        .await
                        .map_err(|_| anyhow!("passphrase prompt failed"))??,
                );
            }
            p.clone().expect("set above")
        };
        let f = file.clone();
        let secret =
            tokio::task::spawn_blocking(move || f.unlock(&pass)).await.map_err(|_| anyhow!("unlock failed"))??;
        self.secrets.lock().unwrap().insert(file.name.clone(), secret.clone());
        Ok(secret)
    }

    // ------------------------------------------------------------------
    // For the agent (MCP tools / CLI)

    /// Addresses and balances on every enabled network, and the limits.
    pub async fn info(&self) -> Result<String> {
        let mut out = String::new();
        for net in networks::enabled(&self.policy) {
            let Some(file) = self.keystore.agent_wallet(net.family) else {
                out.push_str(&format!("{}: no {} wallet\n", net.key, net.family.name()));
                continue;
            };
            let balances = match net.family {
                Family::Evm => {
                    let chain = evm::Chain::new(self.http.clone(), &net);
                    let who = evm::addr(&file.address)?;
                    let native = chain.balance(who).await.map(|b| fmt_units(b, net.native_decimals));
                    let usdc =
                        chain.token_balance(evm::addr(net.usdc)?, who).await.map(|b| fmt_units(b, USDC_DECIMALS));
                    (native, usdc)
                }
                Family::Solana => {
                    let chain = solana::Chain::new(self.http.clone(), &net);
                    let who = solana::pk(&file.address)?;
                    let native = chain.balance(&who).await.map(|b| fmt_units(U256::from(b), 9));
                    let usdc =
                        chain.token_balance(&who, net.usdc).await.map(|b| fmt_units(U256::from(b), USDC_DECIMALS));
                    (native, usdc)
                }
            };
            let show = |r: Result<String>| r.unwrap_or_else(|e| format!("? ({e})"));
            out.push_str(&format!(
                "{}: {} ({}) holds {} {} and {} USDC{}\n",
                net.key,
                file.address,
                file.name,
                show(balances.0),
                net.native,
                show(balances.1),
                "  [REAL MONEY]"
            ));
        }
        let p = &self.policy;
        let spent = self.ledger.spent_today()?;
        let auto = if p.auto_pay_up_to_usd > 0.0 {
            format!(
                "x402 payments up to ${:.2} go through without asking; everything else needs the user's approval",
                p.auto_pay_up_to_usd
            )
        } else {
            "every payment needs the user's approval".to_string()
        };
        out.push_str(&format!(
            "limits: {auto}; at most ${:.2} per payment, ${:.2} per site per day, ${:.2} per day (${spent:.2} spent today).\n",
            p.max_payment_usd, p.site_daily_limit_usd, p.daily_limit_usd
        ));
        Ok(out)
    }

    /// Send the native coin or USDC. Always asks a person.
    pub async fn send(&self, network: &str, to: &str, amount: &str, token: &str) -> Result<String> {
        let net = networks::find(&self.policy, network)?;
        let usdc = token.eq_ignore_ascii_case("usdc");
        anyhow::ensure!(
            usdc || token.is_empty() || token.eq_ignore_ascii_case(net.native) || token == "native",
            "only {} and USDC can be sent on {}",
            net.native,
            net.key
        );
        let symbol = if usdc { "USDC" } else { net.native };
        if self.scams().await.address(to) {
            bail!("refused: {to} is on a list of known scam addresses");
        }
        let transfer_units = if usdc {
            let units: u64 = parse_units(amount, USDC_DECIMALS)?.try_into().map_err(|_| anyhow!("amount too large"))?;
            self.ledger.check("transfers", units, &self.policy)?;
            Some(units)
        } else {
            None
        };
        let reserve = || transfer_units.map(|u| self.ledger.reserve("transfers", u, &self.policy)).transpose();
        let (hash, ok) = match net.family {
            Family::Evm => {
                let w = EvmWallet::new(&*self.secret(Family::Evm).await?)?;
                let chain = evm::Chain::new(self.http.clone(), &net);
                let to_a = evm::addr(to)?;
                let (target, value, data) = if usdc {
                    (evm::addr(net.usdc)?, U256::ZERO, evm::erc20_transfer(to_a, parse_units(amount, USDC_DECIMALS)?))
                } else {
                    (to_a, parse_units(amount, net.native_decimals)?, vec![])
                };
                let tx = chain.prepare(w.address(), Some(target), value, data, None).await?;
                let sim = chain.simulate(w.address(), &tx).await;
                if let Some(f) = sim.fails {
                    bail!("this transfer would fail: {f}");
                }
                let fee = fmt_units(U256::from(tx.gas_limit as u128 * tx.max_fee_per_gas), 18);
                self.ask(
                    format!(
                        "send {amount} {symbol} to {to} on {} (network fee at most {fee} {})",
                        net.label, net.native
                    ),
                    "wallet",
                    vec![Category::Payment],
                )
                .await
                .inspect_err(|_| {
                    self.log(&format!("send {amount} {symbol} to {to} on {}", net.key), "", "denied", "")
                })?;
                let reservation = reserve()?;
                let (raw, hash) = w.sign_tx(tx)?;
                // A transport failure after submission cannot prove non-delivery.
                if let Some(r) = reservation {
                    r.commit()?;
                }
                chain.send_raw(&raw).await?;
                (hash.clone(), chain.wait(&hash).await)
            }
            Family::Solana => {
                let w = SolWallet::new(&*self.secret(Family::Solana).await?);
                let chain = solana::Chain::new(self.http.clone(), &net);
                let units: u64 = parse_units(amount, if usdc { USDC_DECIMALS } else { 9 })?
                    .try_into()
                    .map_err(|_| anyhow!("amount too large"))?;
                let ixs = chain.transfer_ixs(&w.pubkey(), &solana::pk(to)?, units, usdc.then_some(net.usdc)).await?;
                let (msg, signers) = solana::compile(&w.pubkey(), &ixs, &chain.blockhash().await?, false)?;
                let tx = solana::unsigned_tx(&msg, signers.len());
                let sim = chain.simulate(&tx, &w.pubkey()).await;
                if let Some(f) = sim.fails {
                    bail!("this transfer would fail: {f}");
                }
                self.ask(
                    format!("send {amount} {symbol} to {to} on {} (network fee about 0.000005 SOL)", net.label),
                    "wallet",
                    vec![Category::Payment],
                )
                .await
                .inspect_err(|_| {
                    self.log(&format!("send {amount} {symbol} to {to} on {}", net.key), "", "denied", "")
                })?;
                let reservation = reserve()?;
                let signed = w.sign_transaction(&tx)?;
                if let Some(r) = reservation {
                    r.commit()?;
                }
                let sig = chain.send(&signed).await?;
                (sig.clone(), chain.wait(&sig).await)
            }
        };
        let status = match ok {
            Some(true) => "confirmed",
            Some(false) => "FAILED on chain",
            None => "sent, not confirmed yet",
        };
        self.log(&format!("send {amount} {symbol} to {to} on {}", net.key), "", status, &hash);
        Ok(format!("sent {amount} {symbol} to {to} on {}: {status}\n{}", net.label, net.tx_link(&hash)))
    }

    /// Fetch a URL, paying with x402 if it asks for payment (within limits).
    pub async fn fetch(&self, url: &str, method: &str, body: Option<String>, max_usd: Option<f64>) -> Result<String> {
        let site = host_of(url).context("only http(s) URLs can be fetched")?;
        if let Some(why) = self.scams().await.site(&site) {
            bail!("refused: {why}");
        }
        let method = reqwest::Method::from_bytes(method.to_ascii_uppercase().as_bytes()).context("bad HTTP method")?;
        let request = |header: Option<(String, String)>| {
            let mut rb = self.http.request(method.clone(), url).timeout(std::time::Duration::from_secs(60));
            if let Some(b) = &body {
                rb = rb.header("content-type", "application/json").body(b.clone());
            }
            if let Some((k, v)) = header {
                rb = rb.header(k, v);
            }
            rb
        };
        let first = request(None).send().await.with_context(|| format!("fetching {url}"))?;
        if first.status().as_u16() != 402 {
            return read_response(first, None).await;
        }
        let headers = header_list(first.headers());
        let text = first.text().await.unwrap_or_default();
        let ch =
            x402::parse(&headers, &text).context("the server asked for payment (402), but not in the x402 format")?;
        let paid = self.pay_challenge(&site, &ch, max_usd).await?;
        let second = request(Some((paid.name.clone(), paid.value.clone()))).send().await?;
        read_response(second, Some(paid.summary)).await
    }

    fn choose(&self, ch: &x402::Challenge) -> Result<(x402::Requirement, Network)> {
        let mut reasons = vec![];
        for r in &ch.accepts {
            if r.scheme != "exact" {
                reasons.push(format!("{} uses the '{}' scheme", r.network, r.scheme));
                continue;
            }
            let net = match networks::find(&self.policy, &r.network) {
                Ok(n) => n,
                Err(e) => {
                    reasons.push(e.to_string());
                    continue;
                }
            };
            if !r.asset.eq_ignore_ascii_case(net.usdc) {
                reasons.push(format!("{} asks for token {} (only USDC is supported)", net.key, r.asset));
                continue;
            }
            if self.keystore.agent_wallet(net.family).is_none() {
                reasons.push(format!("{} needs a {} wallet", net.key, net.family.name()));
                continue;
            }
            return Ok((r.clone(), net));
        }
        bail!("the agent can't pay this: {}", reasons.join("; "))
    }

    async fn pay_challenge(&self, site: &str, ch: &x402::Challenge, cap: Option<f64>) -> Result<PaidHeader> {
        if let Some(why) = self.scams().await.site(site) {
            bail!("refused: {why}");
        }
        let (req, net) = self.choose(ch)?;
        let units: u64 = req.amount.parse().context("the payment amount is not a number")?;
        let usd = units as f64 / 1e6;
        let amount = fmt_units(U256::from(units), USDC_DECIMALS);
        if let Some(c) = cap
            && units > crate::limits::limit(c)?
        {
            bail!("not paying: the site asks ${usd:.2}, more than the ${c:.2} allowed for this request");
        }
        if self.scams().await.address(&req.pay_to) {
            bail!("refused: the payment would go to {}, a known scam address", req.pay_to);
        }
        let about = if req.description.is_empty() { String::new() } else { format!(" for \"{}\"", req.description) };
        let what = format!("pay ${usd:.2} ({amount} USDC on {}) to {site}{about}", net.label);
        let verdict = self
            .ledger
            .check(site, units, &self.policy)
            .inspect_err(|e| self.log(&what, site, "refused", &e.to_string()))?;
        match verdict {
            Verdict::Ask => self
                .ask(what.clone(), site, vec![Category::Payment])
                .await
                .inspect_err(|_| self.log(&what, site, "denied", ""))?,
            Verdict::Auto => {}
        }
        let reservation = self.ledger.reserve(site, units, &self.policy)?;
        let payload = match net.family {
            Family::Evm => self.x402_evm(&req, &net, units).await?,
            Family::Solana => self.x402_solana(&req, &net, units).await?,
        };
        reservation.commit()?;
        // Counted when signed: the site holds a valid authorization from now on.
        self.log(
            &what,
            site,
            if matches!(verdict, Verdict::Auto) { "signed (within auto limit)" } else { "signed (approved)" },
            "",
        );
        let (name, value) = x402::payment_header(ch, &req, payload);
        Ok(PaidHeader {
            name,
            value,
            summary: format!("signed a payment of ${usd:.2} ({amount} USDC on {}) to {site}", net.key),
        })
    }

    async fn x402_evm(&self, req: &x402::Requirement, net: &Network, units: u64) -> Result<Value> {
        let w = EvmWallet::new(&*self.secret(Family::Evm).await?)?;
        let token = evm::addr(&req.asset)?;
        let name = match req.extra["name"].as_str() {
            Some(n) => n.to_string(),
            None => evm::Chain::new(self.http.clone(), net).token_info(token).await.0,
        };
        let version = req.extra["version"].as_str().unwrap_or("2");
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs();
        let (after, before) = (now.saturating_sub(600), now + req.max_timeout_seconds.max(30));
        let mut nonce = [0u8; 32];
        getrandom::fill(&mut nonce).map_err(|e| anyhow!("no randomness: {e}"))?;
        let td = evm::transfer_authorization(
            &name,
            version,
            net.chain_id,
            token,
            w.address(),
            evm::addr(&req.pay_to)?,
            U256::from(units),
            after,
            before,
            B256::from(nonce),
        )?;
        Ok(json!({
            "signature": w.sign_typed(&td)?,
            "authorization": {
                "from": w.address().to_checksum(None), "to": req.pay_to, "value": units.to_string(),
                "validAfter": after.to_string(), "validBefore": before.to_string(), "nonce": evm::hex(&nonce)
            }
        }))
    }

    async fn x402_solana(&self, req: &x402::Requirement, net: &Network, units: u64) -> Result<Value> {
        let fee_payer =
            req.extra["feePayer"].as_str().context("the payment request names no fee payer (extra.feePayer)")?;
        let w = SolWallet::new(&*self.secret(Family::Solana).await?);
        let chain = solana::Chain::new(self.http.clone(), net);
        let (token_program, decimals) = chain.mint_info(&req.asset).await?;
        let mint = solana::pk(&req.asset)?;
        let src = solana::ata(&w.pubkey(), &mint, &token_program)?;
        let dst = solana::ata(&solana::pk(&req.pay_to)?, &mint, &token_program)?;
        let mut ixs = solana::compute_budget(20_000, 1)?;
        ixs.push(solana::transfer_checked(&src, &mint, &dst, &w.pubkey(), units, decimals, &token_program));
        let (msg, signers) = solana::compile(&solana::pk(fee_payer)?, &ixs, &chain.blockhash().await?, true)?;
        let tx = w.sign_transaction(&solana::unsigned_tx(&msg, signers.len()))?;
        Ok(json!({ "transaction": B64.encode(tx) }))
    }

    // ------------------------------------------------------------------
    // For web3 apps in the browser

    fn is_connected(&self, origin: &str, f: Family) -> bool {
        self.connected.lock().unwrap().get(origin).is_some_and(|s| s.contains(&f))
    }

    async fn connect(&self, origin: &str, host: &str, family: Family) -> Result<WalletFile> {
        let file = self.agent_file(family)?;
        if self.is_connected(origin, family) {
            return Ok(file);
        }
        if let Some(why) = self.scams().await.site(host) {
            self.log("connect", host, "refused", &why);
            bail!("refused: {why}");
        }
        let what = format!("let {host} see the agent's {} wallet address ({})", family.name(), short(&file.address));
        self.ask(what.clone(), host, vec![Category::WalletConnect])
            .await
            .inspect_err(|_| self.log("connect", host, "denied", ""))?;
        self.connected.lock().unwrap().entry(origin.to_string()).or_default().insert(family);
        self.log("connect", host, "approved", &short(&file.address));
        Ok(file)
    }

    fn site_network(&self, origin: &str) -> Result<Network> {
        if let Some(key) = self.site_chain.lock().unwrap().get(origin) {
            return networks::find(&self.policy, key);
        }
        networks::enabled(&self.policy)
            .into_iter()
            .find(|n| n.family == Family::Evm)
            .context("no EVM network is enabled")
    }

    async fn evm_request(&self, origin: &str, method: &str, params: &Value) -> Result<Value, AppError> {
        let host = host_of(origin).unwrap_or_default();
        let net = self.site_network(origin)?;
        let me = self.keystore.agent_wallet(Family::Evm).map(|f| f.address);
        match method {
            "eth_chainId" => Ok(json!(format!("{:#x}", net.chain_id))),
            "net_version" => Ok(json!(net.chain_id.to_string())),
            "eth_accounts" => Ok(if self.is_connected(origin, Family::Evm) { json!([me]) } else { json!([]) }),
            "eth_requestAccounts" => {
                let f = self.connect(origin, &host, Family::Evm).await?;
                Ok(json!([f.address]))
            }
            "wallet_requestPermissions" => {
                self.connect(origin, &host, Family::Evm).await?;
                Ok(json!([{ "parentCapability": "eth_accounts" }]))
            }
            "wallet_getPermissions" => Ok(if self.is_connected(origin, Family::Evm) {
                json!([{ "parentCapability": "eth_accounts" }])
            } else {
                json!([])
            }),
            "wallet_revokePermissions" => {
                if let Some(s) = self.connected.lock().unwrap().get_mut(origin) {
                    s.remove(&Family::Evm);
                }
                Ok(Value::Null)
            }
            "wallet_switchEthereumChain" | "wallet_addEthereumChain" => {
                let id = params[0]["chainId"]
                    .as_str()
                    .and_then(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok());
                let Some(id) = id else { return Err(AppError::new(-32602, "missing chainId")) };
                match networks::by_chain_id(&self.policy, id) {
                    Ok(n) => {
                        self.site_chain.lock().unwrap().insert(origin.to_string(), n.key.to_string());
                        Ok(Value::Null)
                    }
                    Err(e) => Err(AppError::new(4902, format!("{e}"))),
                }
            }
            "eth_sendTransaction" => self.evm_send(origin, &host, &net, &params[0]).await,
            "personal_sign" => self.evm_personal_sign(origin, &host, params, me.as_deref()).await,
            "eth_signTypedData_v4" | "eth_signTypedData_v3" | "eth_signTypedData" => {
                self.evm_sign_typed(origin, &host, &net, params, me.as_deref()).await
            }
            "eth_sign" => Err(AppError::new(
                4200,
                "refused: eth_sign can sign anything, including transactions, without showing what",
            )),
            "wallet_watchAsset" => Ok(json!(false)),
            m if EVM_READ_METHODS.contains(&m) => {
                let chain = evm::Chain::new(self.http.clone(), &net);
                chain.proxy(m, params.clone()).await.map_err(|e| AppError::new(-32603, e.to_string()))
            }
            other => Err(AppError::new(4200, format!("the agent wallet doesn't support {other}"))),
        }
    }

    fn require_connected(&self, origin: &str, family: Family) -> Result<(), AppError> {
        if self.is_connected(origin, family) { Ok(()) } else { Err(AppError::new(4100, "connect the wallet first")) }
    }

    async fn evm_send(&self, origin: &str, host: &str, net: &Network, tx: &Value) -> Result<Value, AppError> {
        self.require_connected(origin, Family::Evm)?;
        let w = EvmWallet::new(&*self.secret(Family::Evm).await?)?;
        if let Some(from) = tx["from"].as_str()
            && !from.eq_ignore_ascii_case(&w.address().to_checksum(None))
        {
            return Err(AppError::new(4100, "the transaction is not from the agent's wallet"));
        }
        let to = tx["to"].as_str().filter(|s| !s.is_empty()).map(evm::addr).transpose()?;
        let value = match tx["value"].as_str() {
            Some(v) => U256::from_str_radix(v.trim_start_matches("0x"), 16).map_err(|_| anyhow!("bad value"))?,
            None => U256::ZERO,
        };
        let data = evm::unhex(tx["data"].as_str().or_else(|| tx["input"].as_str()).unwrap_or("0x"))?;
        let gas = tx["gas"].as_str().and_then(|g| u64::from_str_radix(g.trim_start_matches("0x"), 16).ok());
        let scams = self.scams().await;
        let mut involved: Vec<String> = to.iter().map(|a| format!("{a:#x}")).collect();
        if data.len() >= 36 {
            involved.push(evm::hex(&data[16..36])); // first argument (spender / recipient)
        }
        if let Some(bad) = involved.iter().find(|a| scams.address(a)) {
            self.log("transaction", host, "refused", "scam address");
            return Err(AppError::new(4001, format!("refused: the transaction involves {bad}, a known scam address")));
        }
        let chain = evm::Chain::new(self.http.clone(), net);
        let prepared = chain.prepare(w.address(), to, value, data, gas).await?;
        let (what, warnings) = evm::describe_call(to, value, &prepared.input, net.native);
        let sim = chain.simulate(w.address(), &prepared).await;
        if let Some(f) = &sim.fails {
            self.log(&what, host, "refused", "would fail");
            return Err(AppError::new(4001, format!("refused: this transaction would fail ({f})")));
        }
        let fee = fmt_units(U256::from(prepared.gas_limit as u128 * prepared.max_fee_per_gas), 18);
        let summary = compose(
            &format!("sign a transaction on {} for {host}: {what}", net.label),
            sim_text(sim.ran, &sim.changes, &sim.grants),
            &warnings,
            &format!("network fee at most {fee} {}", net.native),
        );
        self.ask(summary, host, vec![Category::Signature])
            .await
            .inspect_err(|_| self.log(&what, host, "denied", ""))?;
        let (raw, hash) = w.sign_tx(prepared)?;
        chain.send_raw(&raw).await?;
        self.log(&what, host, "sent", &hash);
        Ok(json!(hash))
    }

    async fn evm_personal_sign(
        &self,
        origin: &str,
        host: &str,
        params: &Value,
        me: Option<&str>,
    ) -> Result<Value, AppError> {
        self.require_connected(origin, Family::Evm)?;
        let (a, b) = (params[0].as_str().unwrap_or_default(), params[1].as_str().unwrap_or_default());
        // Apps disagree on the order of [message, address].
        let msg = if me.is_some_and(|m| a.eq_ignore_ascii_case(m)) { b } else { a };
        let bytes = if msg.starts_with("0x") {
            evm::unhex(msg).unwrap_or_else(|_| msg.as_bytes().to_vec())
        } else {
            msg.as_bytes().to_vec()
        };
        let what = evm::describe_message(&bytes, host).map_err(|e| AppError::new(4001, format!("refused: {e}")))?;
        self.ask(format!("{what} (asked by {host})"), host, vec![Category::Signature])
            .await
            .inspect_err(|_| self.log(&what, host, "denied", ""))?;
        let w = EvmWallet::new(&*self.secret(Family::Evm).await?)?;
        self.log(&what, host, "signed", "");
        Ok(json!(w.sign_message(&bytes)?))
    }

    async fn evm_sign_typed(
        &self,
        origin: &str,
        host: &str,
        net: &Network,
        params: &Value,
        me: Option<&str>,
    ) -> Result<Value, AppError> {
        self.require_connected(origin, Family::Evm)?;
        let raw = if me.is_some_and(|m| params[0].as_str().is_some_and(|a| a.eq_ignore_ascii_case(m))) {
            &params[1]
        } else {
            &params[0]
        };
        let v: Value = match raw {
            Value::String(s) => {
                serde_json::from_str(s).map_err(|e| AppError::new(-32602, format!("bad typed data: {e}")))?
            }
            other => other.clone(),
        };
        let td: TypedData =
            serde_json::from_value(v.clone()).map_err(|e| AppError::new(-32602, format!("bad typed data: {e}")))?;
        let (what, warnings) =
            evm::describe_typed(&td, net.chain_id).map_err(|e| AppError::new(4001, format!("refused: {e}")))?;
        let scams = self.scams().await;
        for k in ["spender", "to", "operator"] {
            if let Some(a) = v["message"][k].as_str()
                && scams.address(a)
            {
                return Err(AppError::new(4001, format!("refused: the signature involves {a}, a known scam address")));
            }
        }
        let summary = compose(&format!("{what} (asked by {host} on {})", net.label), String::new(), &warnings, "");
        self.ask(summary, host, vec![Category::Signature])
            .await
            .inspect_err(|_| self.log(&what, host, "denied", ""))?;
        let w = EvmWallet::new(&*self.secret(Family::Evm).await?)?;
        self.log(&what, host, "signed", "");
        Ok(json!(w.sign_typed(&td)?))
    }

    async fn solana_request(&self, origin: &str, method: &str, params: &Value) -> Result<Value, AppError> {
        let host = host_of(origin).unwrap_or_default();
        match method {
            "connect" => {
                let f = self.connect(origin, &host, Family::Solana).await?;
                let key = solana::pk(&f.address)?;
                Ok(json!({ "address": f.address, "publicKey": B64.encode(key) }))
            }
            "disconnect" => {
                if let Some(s) = self.connected.lock().unwrap().get_mut(origin) {
                    s.remove(&Family::Solana);
                }
                Ok(Value::Null)
            }
            "signTransaction" | "signAndSendTransaction" => {
                self.require_connected(origin, Family::Solana)?;
                let net = networks::find(&self.policy, params["chain"].as_str().unwrap_or("solana:mainnet"))?;
                let tx = B64
                    .decode(params["transaction"].as_str().unwrap_or_default())
                    .map_err(|_| AppError::new(-32602, "bad transaction"))?;
                let parsed = solana::parse_tx(&tx)?;
                let w = SolWallet::new(&*self.secret(Family::Solana).await?);
                let scams = self.scams().await;
                if let Some(bad) = parsed.keys.iter().map(|k| solana::b58(k)).find(|k| scams.address(k)) {
                    return Err(AppError::new(
                        4001,
                        format!("refused: the transaction involves {bad}, a known scam address"),
                    ));
                }
                let (what, warnings) = solana::describe(&parsed, &w.pubkey(), net.usdc);
                let chain = solana::Chain::new(self.http.clone(), &net);
                let sim = chain.simulate(&tx, &w.pubkey()).await;
                if let Some(f) = &sim.fails {
                    return Err(AppError::new(4001, format!("refused: this transaction would fail ({f})")));
                }
                let summary = compose(
                    &format!("sign a transaction on {} for {host}: {what}", net.label),
                    sim_text(sim.ran, &sim.changes, &[]),
                    &warnings,
                    "",
                );
                self.ask(summary, &host, vec![Category::Signature])
                    .await
                    .inspect_err(|_| self.log(&what, &host, "denied", ""))?;
                let signed = w.sign_transaction(&tx)?;
                if method == "signTransaction" {
                    self.log(&what, &host, "signed", "");
                    return Ok(json!({ "signedTransaction": B64.encode(signed) }));
                }
                let sig = chain.send(&signed).await?;
                self.log(&what, &host, "sent", &sig);
                let bytes = bs58::decode(&sig).into_vec().map_err(|_| anyhow!("bad signature from the network"))?;
                Ok(json!({ "signature": B64.encode(bytes) }))
            }
            "signMessage" => {
                self.require_connected(origin, Family::Solana)?;
                let bytes = B64
                    .decode(params["message"].as_str().unwrap_or_default())
                    .map_err(|_| AppError::new(-32602, "bad message"))?;
                let text = std::str::from_utf8(&bytes)
                    .map_err(|_| AppError::new(4001, "refused: the message is binary data that can't be shown"))?;
                if let Some(domain) =
                    text.lines().next().and_then(|l| l.strip_suffix(" wants you to sign in with your Solana account:"))
                    && !domain.trim().eq_ignore_ascii_case(&host)
                {
                    return Err(AppError::new(
                        4001,
                        format!("refused: this sign-in message is for {domain}, but the page is {host}"),
                    ));
                }
                let shown: String = text.chars().take(200).collect();
                let what = format!("sign the message \"{}\" for {host}", shown.replace('\n', " "));
                self.ask(what.clone(), &host, vec![Category::Signature])
                    .await
                    .inspect_err(|_| self.log(&what, &host, "denied", ""))?;
                let w = SolWallet::new(&*self.secret(Family::Solana).await?);
                self.log(&what, &host, "signed", "");
                Ok(json!({ "signature": B64.encode(w.sign(&bytes)) }))
            }
            other => Err(AppError::new(4200, format!("the agent wallet doesn't support {other}"))),
        }
    }
}

fn sim_text(ran: bool, changes: &[evm::Change], grants: &[String]) -> String {
    if !ran {
        return "It could not be simulated on this network, so its effects are unknown.".into();
    }
    let mut parts: Vec<String> = changes
        .iter()
        .map(|c| format!("{} {} {}", if c.incoming { "receives" } else { "SENDS" }, c.amount, c.token))
        .collect();
    parts.extend(grants.iter().cloned());
    if parts.is_empty() {
        "Simulated: no change to the wallet's balances.".into()
    } else {
        format!("Simulated: the wallet {}.", parts.join(", "))
    }
}

fn compose(what: &str, sim: String, warnings: &[String], fee: &str) -> String {
    let mut s = what.to_string();
    if !sim.is_empty() {
        s.push_str(&format!(". {sim}"));
    }
    for w in warnings {
        s.push_str(&format!(" WARNING: {w}."));
    }
    if !fee.is_empty() {
        s.push_str(&format!(" ({fee})"));
    }
    s
}

fn header_list(h: &reqwest::header::HeaderMap) -> Vec<(String, String)> {
    h.iter().map(|(k, v)| (k.as_str().to_lowercase(), v.to_str().unwrap_or_default().to_string())).collect()
}

async fn read_response(resp: reqwest::Response, paid: Option<String>) -> Result<String> {
    let status = resp.status();
    let headers = header_list(resp.headers());
    let kind = headers.iter().find(|(k, _)| k == "content-type").map(|(_, v)| v.clone()).unwrap_or_default();
    let text = resp.text().await.unwrap_or_default();
    let mut out = String::new();
    if let Some(p) = paid {
        out.push_str(&format!("{p}\n"));
        let settled = x402::settlement(&headers);
        if status.as_u16() == 402 {
            // Asked again: the payment was refused.
            let reason = serde_json::from_str::<Value>(&text).ok().and_then(|v| v["error"].as_str().map(String::from));
            out.push_str(&format!(
                "the site did NOT accept the payment: {}\n",
                reason.as_deref().unwrap_or("no reason given")
            ));
        } else if let Some(s) = settled {
            match s["transaction"].as_str() {
                Some(tx) if s["success"] != false => {
                    out.push_str(&format!("payment accepted and settled: transaction {tx}\n"))
                }
                _ => out.push_str(&format!(
                    "payment NOT settled: {}\n",
                    s["errorReason"].as_str().unwrap_or("unknown reason")
                )),
            }
        } else {
            out.push_str("payment accepted (the site sent no settlement details)\n");
        }
    }
    let shown: String = text.chars().take(20_000).collect();
    out.push_str(&format!("status: {status}\ncontent-type: {kind}\n\n{shown}"));
    if text.chars().count() > 20_000 {
        out.push_str("\n… (cut at 20,000 characters)");
    }
    Ok(out)
}

impl WalletProvider for AgentWallet {
    fn page_script(&self, binding: &str, resolve: &str) -> Option<String> {
        if !self.policy.dapps {
            return None;
        }
        let enabled = networks::enabled(&self.policy);
        let evm = self.keystore.agent_wallet(Family::Evm).is_some() && enabled.iter().any(|n| n.family == Family::Evm);
        let sol: Vec<&str> = if self.keystore.agent_wallet(Family::Solana).is_some() {
            enabled.iter().filter(|n| n.family == Family::Solana).map(|n| n.standard_chain).collect()
        } else {
            vec![]
        };
        if !evm && sol.is_empty() {
            return None;
        }
        let config = json!({ "uuid": self.uuid, "evm": evm, "solana": if sol.is_empty() { Value::Null } else { json!({ "chains": sol }) } });
        Some(
            PROVIDER_JS
                .replace("__BINDING__", binding)
                .replace("__RESOLVE__", resolve)
                .replace("__CONFIG__", &config.to_string()),
        )
    }

    fn request<'a>(&'a self, origin: &'a str, request: Value) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            let method = request["method"].as_str().unwrap_or_default();
            let params = &request["params"];
            let result = match request["family"].as_str() {
                Some("evm") => self.evm_request(origin, method, params).await,
                Some("solana") => self.solana_request(origin, method, params).await,
                _ => Err(AppError::new(4200, "unknown wallet type")),
            };
            result.map_err(|e| json!({ "code": e.code, "message": e.message }).to_string())
        })
    }

    fn pay_page<'a>(&'a self, req: &'a PaymentRequired) -> BoxFuture<'a, Result<Option<PaidHeader>, String>> {
        Box::pin(async move {
            let Some(ch) = x402::parse(&req.headers, &req.body) else { return Ok(None) };
            let site = host_of(&req.url).unwrap_or_default();
            self.pay_challenge(&site, &ch, None).await.map(Some).map_err(|e| format!("{e:#}"))
        })
    }

    fn blocked_site(&self, host: &str) -> Option<String> {
        self.scams.get().and_then(|s| s.site(host))
    }
}
