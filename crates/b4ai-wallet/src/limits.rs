//! Spending limits for stablecoin payments, kept per day and per site.

use std::collections::BTreeMap;
use std::path::PathBuf;

use b4ai_guard::WalletPolicy;
use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq)]
pub enum Verdict {
    /// Small enough to go through without asking.
    Auto,
    /// Within the limits, but a person must approve.
    Ask,
    /// Over a hard limit: refused even with approval.
    Refuse(String),
}

#[derive(Default, Serialize, Deserialize)]
struct Day {
    day: String,
    total_usd: f64,
    sites: BTreeMap<String, f64>,
}

pub struct Ledger {
    path: Option<PathBuf>,
    today: Day,
}

impl Ledger {
    /// The ledger file in the wallet folder (`None` keeps it in memory, for tests).
    pub fn open(path: Option<PathBuf>) -> Self {
        let today = path
            .as_ref()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice::<Day>(&b).ok())
            .filter(|d| d.day == today())
            .unwrap_or_else(|| Day { day: today(), ..Default::default() });
        Self { path, today }
    }

    fn roll(&mut self) {
        if self.today.day != today() {
            self.today = Day { day: today(), ..Default::default() };
        }
    }

    pub fn spent_today(&mut self) -> f64 {
        self.roll();
        self.today.total_usd
    }

    pub fn check(&mut self, site: &str, usd: f64, p: &WalletPolicy) -> Verdict {
        self.roll();
        let site_total = self.today.sites.get(site).copied().unwrap_or(0.0);
        if usd > p.max_payment_usd {
            return Verdict::Refuse(format!("${usd:.2} is over the limit of ${:.2} per payment", p.max_payment_usd));
        }
        if self.today.total_usd + usd > p.daily_limit_usd {
            return Verdict::Refuse(format!(
                "it would go over today's limit of ${:.2} (${:.2} spent so far)",
                p.daily_limit_usd, self.today.total_usd
            ));
        }
        if site_total + usd > p.site_daily_limit_usd {
            return Verdict::Refuse(format!(
                "it would go over the limit of ${:.2} per site per day (${site_total:.2} spent on {site} today)",
                p.site_daily_limit_usd
            ));
        }
        if usd <= p.auto_pay_up_to_usd { Verdict::Auto } else { Verdict::Ask }
    }

    pub fn record(&mut self, site: &str, usd: f64) {
        self.roll();
        self.today.total_usd += usd;
        *self.today.sites.entry(site.to_string()).or_default() += usd;
        if let Some(p) = &self.path
            && let Ok(bytes) = serde_json::to_vec_pretty(&self.today)
        {
            let _ = std::fs::write(p, bytes);
        }
    }
}

fn today() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    // Days since epoch is enough to tell days apart.
    (secs / 86_400).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits() {
        let p = WalletPolicy {
            auto_pay_up_to_usd: 0.10,
            max_payment_usd: 1.0,
            daily_limit_usd: 2.0,
            site_daily_limit_usd: 1.5,
            ..Default::default()
        };
        let mut l = Ledger::open(None);
        assert_eq!(l.check("a.example", 0.05, &p), Verdict::Auto);
        assert_eq!(l.check("a.example", 0.50, &p), Verdict::Ask);
        assert!(matches!(l.check("a.example", 1.50, &p), Verdict::Refuse(r) if r.contains("per payment")));
        l.record("a.example", 1.0);
        assert!(matches!(l.check("a.example", 0.6, &p), Verdict::Refuse(r) if r.contains("per site")));
        l.record("b.example", 0.9);
        assert!(matches!(l.check("c.example", 0.2, &p), Verdict::Refuse(r) if r.contains("today's limit")));
        assert!((l.spent_today() - 1.9).abs() < 1e-9);
    }
}
