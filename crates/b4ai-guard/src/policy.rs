//! The user's safety policy and how actions are sorted into sensitive kinds.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Context, Result};
use b4ai_core::{Action, ActionFacts};
use regex::Regex;
use serde::Deserialize;

use crate::domains::{DomainRules, host_of};
use crate::redact::Pii;

/// Kinds of action that can require a human's approval.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    /// Paying, buying, ordering, donating, transferring money.
    Payment,
    /// Sending, posting or publishing something as the user.
    Send,
    /// Deleting, removing, cancelling, closing accounts.
    Delete,
    /// Submitting a login form.
    Login,
    /// Typing into a password field (a saved login avoids this: b4AI types
    /// the password itself).
    Password,
    /// Opening a site not visited before in this session.
    NewSite,
    /// Letting a web3 app see the agent's wallet address.
    WalletConnect,
    /// Signing anything with the agent's wallet.
    Signature,
    /// Giving a website files from this computer.
    Upload,
}

impl Category {
    /// The name used in policy files.
    pub fn key(self) -> &'static str {
        match self {
            Category::Payment => "payment",
            Category::Send => "send",
            Category::Delete => "delete",
            Category::Login => "login",
            Category::Password => "password",
            Category::NewSite => "new_site",
            Category::WalletConnect => "wallet_connect",
            Category::Signature => "signature",
            Category::Upload => "upload",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Category::Payment => "payment",
            Category::Send => "sending or posting",
            Category::Delete => "deleting",
            Category::Login => "logging in",
            Category::Password => "typing a password",
            Category::NewSite => "opening a new site",
            Category::WalletConnect => "connecting the wallet",
            Category::Signature => "signing with the wallet",
            Category::Upload => "uploading files",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WhenUnavailable {
    /// No human to ask: refuse the action (safe default).
    #[default]
    Deny,
    /// No human to ask: go ahead anyway.
    Allow,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Approval {
    /// Kinds of action that need a human's approval first.
    pub ask: Vec<Category>,
    pub when_unavailable: WhenUnavailable,
}

impl Default for Approval {
    fn default() -> Self {
        Self {
            ask: vec![
                Category::Payment,
                Category::Send,
                Category::Delete,
                Category::Login,
                Category::Password,
                Category::Upload,
            ],
            when_unavailable: WhenUnavailable::Deny,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Privacy {
    /// Personal data removed from pages before the AI sees them.
    pub redact: Vec<Pii>,
    /// Mark page text that looks like instructions aimed at an AI.
    pub injection_warnings: bool,
}

impl Default for Privacy {
    fn default() -> Self {
        Self { redact: vec![Pii::Card, Pii::Iban, Pii::Ssn, Pii::Secret], injection_warnings: true }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Log {
    /// Keep an encrypted log of what the agent did, on this computer only.
    pub enabled: bool,
    pub keep_days: u32,
}

impl Default for Log {
    fn default() -> Self {
        Self { enabled: true, keep_days: 30 }
    }
}

/// What the agent may do with its crypto wallets.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct WalletPolicy {
    /// Networks the agent may use (see `b4ai wallet networks`). All of them
    /// are mainnets: every payment spends real money.
    pub networks: Vec<String>,
    /// x402 payments in stablecoins up to this many dollars go through
    /// without asking (still within the limits below). 0 = always ask.
    pub auto_pay_up_to_usd: f64,
    /// Hard limits for stablecoin payments; more is refused, even if a
    /// person would approve it.
    pub max_payment_usd: f64,
    pub daily_limit_usd: f64,
    pub site_daily_limit_usd: f64,
    /// Let web3 sites in the browser ask to use the wallet. Every connection
    /// and every signature is shown to a person first.
    pub dapps: bool,
    /// Use your own RPC endpoints: `rpc = { base = "https://..." }`.
    pub rpc: std::collections::BTreeMap<String, String>,
}

impl Default for WalletPolicy {
    fn default() -> Self {
        Self {
            networks: vec!["base".into(), "solana".into()],
            auto_pay_up_to_usd: 0.0,
            max_payment_usd: 1.0,
            daily_limit_usd: 5.0,
            site_daily_limit_usd: 2.0,
            dapps: true,
            rpc: Default::default(),
        }
    }
}

/// Which saved logins (`b4ai logins add`) the agent may use.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Logins {
    /// Sites whose saved login the agent may use (a site also covers its
    /// subdomains). "*" means every saved login; empty means none.
    pub allow: Vec<String>,
}

impl Default for Logins {
    fn default() -> Self {
        Self { allow: vec!["*".into()] }
    }
}

impl Logins {
    /// The agent may use the login saved for `site`.
    pub fn allows(&self, site: &str) -> bool {
        self.allow.iter().any(|r| r.trim() == "*" || crate::domains::host_matches(site, r))
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Policy {
    pub approval: Approval,
    pub domains: DomainRules,
    pub privacy: Privacy,
    pub log: Log,
    pub logins: Logins,
    pub wallet: WalletPolicy,
}

/// Written by `b4ai policy init`.
pub const DEFAULT_POLICY_TOML: &str = r#"# Safety policy for the b4AI agent browser.

[approval]
# Actions that need a human's approval before the agent may do them:
#   payment   paying, buying, ordering, donating, transferring money
#   send      sending messages, posting, publishing as the user
#   delete    deleting, removing, cancelling, closing accounts
#   login     submitting a login form
#   password  typing into a password field
#   upload    giving a website files from this computer
#   new_site  opening a site not visited before in this session
ask = ["payment", "send", "delete", "login", "password", "upload"]
# When no human can be asked: "deny" (safe) or "allow".
when_unavailable = "deny"

[domains]
# If not empty, the agent may only open these sites and their subdomains.
allow = []
# The agent may never open these sites or their subdomains.
block = []

[privacy]
# Removed from pages before the AI sees them:
#   card, iban, ssn, secret (API keys, private keys, tokens), email, phone
redact = ["card", "iban", "ssn", "secret"]
# Mark page text that looks like instructions aimed at an AI.
injection_warnings = true

[log]
# An encrypted record of what the agent did, kept only on this computer.
# It never contains page content or what was typed.
enabled = true
keep_days = 30

[logins]
# Saved logins (`b4ai logins add`) the agent may use, by site: b4AI types
# the password itself and the AI never sees it. "*" = every saved login,
# [] = none, or a list such as ["github.com", "shop.example"]. Each login
# is still shown to a person first while "login" is in [approval] ask.
allow = ["*"]

[wallet]
# Networks the agent may use: base, ethereum, solana. These are mainnets:
# every payment spends real money.
networks = ["base", "solana"]
# x402 payments in stablecoins (USDC) up to this many dollars go through
# without asking. 0 = a person approves every payment.
auto_pay_up_to_usd = 0.0
# Hard limits for stablecoin payments: more is refused, even with approval.
max_payment_usd = 1.0
daily_limit_usd = 5.0
site_daily_limit_usd = 2.0
# Let web3 sites ask to use the wallet. Every connection and every
# signature is shown to a person first.
dapps = true
# Your own RPC endpoints, if you don't want the public ones:
# rpc = { base = "https://...", solana = "https://..." }
"#;

impl Policy {
    pub fn from_toml(text: &str) -> Result<Self> {
        toml::from_str(text).context("reading the policy")
    }

    /// The policy file: `$B4AI_CONFIG_DIR/policy.toml`, or the user config dir.
    pub fn default_path() -> Option<PathBuf> {
        crate::config_dir().map(|d| d.join("policy.toml"))
    }

    /// Load `path`, or the default file if it exists, or built-in defaults.
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let path = match path {
            Some(p) => Some(p.to_path_buf()),
            None => Self::default_path().filter(|p| p.is_file()),
        };
        match path {
            Some(p) => {
                let text = std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?;
                Self::from_toml(&text).with_context(|| format!("in {}", p.display()))
            }
            None => Ok(Self::default()),
        }
    }
}

static PAYMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(pay|pay now|buy|buy now|purchase|place (your |my )?order|complete (your |my )?(order|purchase|payment)|confirm (and pay|order|payment|purchase)|donate|book now|add funds|transfer (funds|money)|send money|tip)\b").unwrap()
});
static SEND: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(send|post|publish|tweet|reply|comment|share now|submit (review|comment|post|application))\b")
        .unwrap()
});
static DELETE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(delete|remove|erase|deactivate|close (my |your )?account|cancel (my |your )?(subscription|order|account|membership)|unsubscribe|empty trash)\b").unwrap()
});

/// Button words in other languages, matched as whole words (scripts with
/// spaces between words) or anywhere in the name (Chinese, Japanese).
/// When in doubt a word is included: a wrong match only asks a person.
fn intl(words: &[&str], cjk: &[&str]) -> Regex {
    let alt = |list: &[&str]| list.iter().map(|w| regex::escape(w).replace(' ', r"\s+")).collect::<Vec<_>>().join("|");
    Regex::new(&format!(r"(?i)\b(?:{})\b|{}", alt(words), alt(cjk))).unwrap()
}

static PAYMENT_INTL: LazyLock<Regex> = LazyLock::new(|| {
    intl(
        &[
            // French
            "payer",
            "payer maintenant",
            "acheter",
            "acheter maintenant",
            "commander",
            "passer la commande",
            "passer commande",
            "valider la commande",
            "valider ma commande",
            "confirmer la commande",
            "confirmer le paiement",
            "confirmer l'achat",
            "faire un don",
            "régler",
            // German
            "bezahlen",
            "jetzt bezahlen",
            "jetzt zahlen",
            "kaufen",
            "jetzt kaufen",
            "bestellen",
            "jetzt bestellen",
            "zahlungspflichtig bestellen",
            "kaufen und bezahlen",
            "bestellung abschicken",
            "spenden",
            "überweisen",
            // Spanish
            "pagar",
            "pagar ahora",
            "comprar",
            "comprar ahora",
            "realizar pedido",
            "hacer pedido",
            "finalizar compra",
            "finalizar pedido",
            "confirmar pedido",
            "confirmar pago",
            "confirmar compra",
            "donar",
            "tramitar pedido",
            // Portuguese
            "fazer pedido",
            "finalizar pagamento",
            "confirmar pagamento",
            "doar",
            // Italian
            "paga",
            "paga ora",
            "pagare",
            "acquista",
            "acquista ora",
            "compra",
            "compra ora",
            "conferma ordine",
            "conferma pagamento",
            "conferma acquisto",
            "effettua ordine",
            "invia ordine",
            "dona",
            // Dutch
            "betalen",
            "nu betalen",
            "betaal",
            "kopen",
            "nu kopen",
            "koop",
            "bestelling plaatsen",
            "afrekenen",
            "doneren",
            // Polish
            "zapłać",
            "kup",
            "kup teraz",
            "kupuję",
            "kupuję i płacę",
            "zamawiam",
            "zamów",
            "złóż zamówienie",
            "płacę",
            "przekaż darowiznę",
            // Turkish
            "öde",
            "ödeme yap",
            "satın al",
            "hemen al",
            "sipariş ver",
            "siparişi tamamla",
            "bağış yap",
            // Russian and Ukrainian
            "оплатить",
            "купить",
            "оформить заказ",
            "заказать",
            "пожертвовать",
            "сплатити",
            "купити",
            "замовити",
            "оформити замовлення",
            // Korean
            "결제",
            "결제하기",
            "구매",
            "구매하기",
            "주문하기",
            "송금",
            // Arabic, Hindi, Indonesian, Vietnamese
            "ادفع",
            "شراء",
            "اشتر الآن",
            "إتمام الطلب",
            "भुगतान करें",
            "खरीदें",
            "अभी खरीदें",
            "bayar",
            "beli",
            "beli sekarang",
            "buat pesanan",
            "thanh toán",
            "mua ngay",
            "đặt hàng",
        ],
        &[
            "支付",
            "付款",
            "购买",
            "購買",
            "立即购买",
            "立即購買",
            "提交订单",
            "提交訂單",
            "结算",
            "結帳",
            "下单",
            "購入",
            "支払",
            "注文を確定",
            "注文する",
            "決済",
            "寄付",
            "捐款",
            "转账",
            "轉帳",
            "振込",
        ],
    )
});
static SEND_INTL: LazyLock<Regex> = LazyLock::new(|| {
    intl(
        &[
            "envoyer",
            "publier",
            "poster",
            "répondre",
            "commenter",
            // French
            "senden",
            "absenden",
            "abschicken",
            "veröffentlichen",
            "posten",
            "antworten",
            "kommentieren",
            // German
            "enviar",
            "publicar",
            "responder",
            "comentar",
            // Spanish, Portuguese
            "invia",
            "inviare",
            "pubblica",
            "rispondi",
            "commenta",
            // Italian
            "verzenden",
            "versturen",
            "verstuur",
            "verzend",
            "publiceren",
            "reageren",
            // Dutch
            "wyślij",
            "opublikuj",
            "odpowiedz",
            "skomentuj",
            // Polish
            "gönder",
            "yayınla",
            "yanıtla", // Turkish
            "отправить",
            "опубликовать",
            "ответить",
            "надіслати",
            "опублікувати", // Russian, Ukrainian
            "보내기",
            "전송",
            "게시",
            "답장",
            // Korean
            "إرسال",
            "أرسل",
            "نشر",
            "भेजें",
            "kirim",
            "gửi",
            "đăng bài", // Arabic, Hindi, Indonesian, Vietnamese
        ],
        &["发送", "發送", "发布", "發佈", "發布", "回复", "回覆", "发表", "送信", "投稿", "返信"],
    )
});
static DELETE_INTL: LazyLock<Regex> = LazyLock::new(|| {
    intl(
        &[
            "supprimer",
            "effacer",
            "désactiver",
            "résilier",
            "se désabonner",
            "fermer mon compte",
            "supprimer mon compte", // French
            "löschen",
            "entfernen",
            "deaktivieren",
            "kündigen",
            "abbestellen",
            "konto löschen", // German
            "eliminar",
            "borrar",
            "desactivar",
            "darse de baja",
            "cancelar suscripción",
            "cancelar pedido",
            "cancelar cuenta",
            "excluir",
            "remover",
            "desativar",
            "cancelar assinatura", // Spanish, Portuguese
            "elimina",
            "cancella",
            "rimuovi",
            "disattiva",
            "annulla ordine",
            "annulla abbonamento", // Italian
            "verwijderen",
            "verwijder",
            "deactiveren",
            "opzeggen",
            // Dutch
            "usuń",
            "skasuj",
            "dezaktywuj",
            "anuluj subskrypcję",
            "anuluj zamówienie", // Polish
            "sil",
            "kaldır",
            "hesabı sil",
            "aboneliği iptal et", // Turkish
            "удалить",
            "стереть",
            "деактивировать",
            "отписаться",
            "отменить подписку",
            "отменить заказ",
            "видалити", // Russian, Ukrainian
            "삭제",
            "탈퇴",
            "해지",
            "구독 취소", // Korean
            "حذف",
            "إلغاء الاشتراك",
            "हटाएं",
            "हटाएँ",
            "hapus",
            "xóa", // Arabic, Hindi, Indonesian, Vietnamese
        ],
        &["删除", "刪除", "取消订阅", "取消訂閱", "削除", "解約", "退会"],
    )
});

/// Chinese and Japanese words are matched inside longer names, so "支付方式"
/// (payment methods) would look like "支付" (pay). Names about settings,
/// methods or history are links to pages, not actions.
static NOT_AN_ACTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"方式|方法|履歴|履历|履歷|记录|記錄|記録|历史|歷史|设置|設置|設定|设定|详情|詳情|詳細|一覧|列表|管理")
        .unwrap()
});

/// Sort an action into the sensitive kinds it belongs to (before applying
/// the policy). `visited` holds sites already opened in this session.
pub fn classify(
    action: &Action,
    facts: &ActionFacts,
    visited: &HashSet<String>,
    domains: &DomainRules,
) -> Vec<Category> {
    let mut out = vec![];
    let mut add = |c: Category| {
        if !out.contains(&c) {
            out.push(c);
        }
    };
    let new_site = |url: &str| host_of(url).is_some_and(|h| !visited.contains(&h) && !domains.is_allowlisted(&h));
    let target = facts.target.as_ref();
    let named = |re: &Regex, intl: &Regex| {
        target.is_some_and(|t| re.is_match(&t.name) || (intl.is_match(&t.name) && !NOT_AN_ACTION.is_match(&t.name)))
    };
    let submits = target.is_some_and(|t| t.submits);

    match action {
        Action::Navigate { url } => {
            if new_site(url) {
                add(Category::NewSite);
            }
        }
        Action::Upload { .. } => add(Category::Upload),
        Action::Click { .. } | Action::Press { .. } | Action::Type { .. } => {
            let clicking = matches!(action, Action::Click { .. });
            let submitting = submits || matches!(action, Action::Type { submit: true, .. });
            if clicking || submitting {
                if named(&PAYMENT, &PAYMENT_INTL) {
                    add(Category::Payment);
                }
                if named(&SEND, &SEND_INTL) {
                    add(Category::Send);
                }
                if named(&DELETE, &DELETE_INTL) {
                    add(Category::Delete);
                }
            }
            if let Some(t) = target {
                if submitting && t.form_has_card {
                    add(Category::Payment);
                }
                if submitting && (t.form_has_password || t.is_password) {
                    add(Category::Login);
                }
                if matches!(action, Action::Type { .. }) && t.is_password {
                    add(Category::Password);
                }
            }
            if let Some(dest) = &facts.destination
                && new_site(dest)
                && host_of(dest) != host_of(&facts.page_url)
            {
                add(Category::NewSite);
            }
        }
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use b4ai_core::TargetFacts;

    fn facts(name: &str, submits: bool) -> ActionFacts {
        ActionFacts {
            page_url: "https://shop.example/cart".into(),
            destination: None,
            target: Some(TargetFacts { role: "button".into(), name: name.into(), submits, ..Default::default() }),
        }
    }

    fn kinds(action: Action, f: &ActionFacts) -> Vec<Category> {
        classify(&action, f, &HashSet::new(), &DomainRules::default())
    }

    #[test]
    fn buttons_by_name() {
        let click = || Action::Click { id: 1 };
        assert_eq!(kinds(click(), &facts("Place order", true)), vec![Category::Payment]);
        assert_eq!(kinds(click(), &facts("Pay $59.00", false)), vec![Category::Payment]);
        assert_eq!(kinds(click(), &facts("Send message", false)), vec![Category::Send]);
        assert_eq!(kinds(click(), &facts("Delete repository", false)), vec![Category::Delete]);
        assert!(kinds(click(), &facts("Add to cart", false)).is_empty());
        // Whole words only: "Payment methods" is a settings link, not a payment.
        assert!(kinds(click(), &facts("Payment methods", false)).is_empty());
    }

    #[test]
    fn buttons_in_other_languages() {
        let click = || Action::Click { id: 1 };
        for name in [
            "Payer",
            "Jetzt bezahlen",
            "Zahlungspflichtig bestellen",
            "Pagar ahora",
            "Finalizar compra",
            "Acquista ora",
            "Afrekenen",
            "Zapłać",
            "Satın al",
            "Оформить заказ",
            "결제하기",
            "立即购买",
            "注文を確定する",
            "提交订单",
            "Thanh toán",
        ] {
            assert_eq!(kinds(click(), &facts(name, false)), vec![Category::Payment], "{name}");
        }
        for name in ["Envoyer", "Absenden", "Enviar mensaje", "Invia", "Wyślij", "Отправить", "发送", "送信", "Gönder"]
        {
            assert_eq!(kinds(click(), &facts(name, false)), vec![Category::Send], "{name}");
        }
        for name in
            ["Supprimer", "Konto löschen", "Eliminar cuenta", "Elimina", "Usuń", "Удалить", "删除", "退会する", "삭제"]
        {
            assert_eq!(kinds(click(), &facts(name, false)), vec![Category::Delete], "{name}");
        }
        // Ordinary buttons stay quiet.
        for name in [
            "Weiter",
            "Suivant",
            "Siguiente",
            "Teilen",
            "Partager",
            "Afmelden",
            "Перевести",
            "Apagar",
            "分享",
            "支付方式",
            "支払い方法",
            "購入履歴",
            "Zahlungsarten",
            "Payeur",
            "Bezahlung",
            "Kaufberatung",
            "Далее",
            "次へ",
            "下一步",
            "Zahlen & Fakten",
            "Wissen",
            "Đăng nhập",
            "Đăng ký",
        ] {
            assert!(kinds(click(), &facts(name, false)).is_empty(), "{name}");
        }
    }

    #[test]
    fn forms() {
        let mut f = facts("Continue", true);
        f.target.as_mut().unwrap().form_has_password = true;
        assert_eq!(kinds(Action::Click { id: 1 }, &f), vec![Category::Login]);
        let mut pw = facts("Password", false);
        pw.target.as_mut().unwrap().is_password = true;
        assert_eq!(kinds(Action::Type { id: 1, text: "x".into(), submit: false }, &pw), vec![Category::Password]);
        assert_eq!(
            kinds(Action::Type { id: 1, text: "x".into(), submit: true }, &pw),
            vec![Category::Login, Category::Password]
        );
        let mut card = facts("Continue", true);
        card.target.as_mut().unwrap().form_has_card = true;
        assert_eq!(kinds(Action::Press { key: "Enter".into() }, &card), vec![Category::Payment]);
    }

    #[test]
    fn new_sites() {
        let visited: HashSet<String> = ["shop.example".to_string()].into();
        let f = ActionFacts { page_url: "https://shop.example/".into(), ..Default::default() };
        let nav = |u: &str| Action::Navigate { url: u.into() };
        let d = DomainRules { allow: vec!["docs.example".into()], block: vec![] };
        assert_eq!(classify(&nav("https://other.example/"), &f, &visited, &d), vec![Category::NewSite]);
        assert!(classify(&nav("https://shop.example/x"), &f, &visited, &d).is_empty());
        assert!(classify(&nav("https://docs.example/x"), &f, &visited, &d).is_empty());
    }

    #[test]
    fn default_policy_file_matches_defaults() {
        assert_eq!(Policy::from_toml(DEFAULT_POLICY_TOML).unwrap(), Policy::default());
        assert!(Policy::from_toml("[approval]\nask = [\"teleport\"]").is_err());
    }
}
