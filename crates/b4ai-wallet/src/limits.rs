//! Daily USDC accounting. The sidecar lock survives atomic replacement of spending.json.
use anyhow::{Context, Result, ensure};
use b4ai_guard::WalletPolicy;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    path::PathBuf,
};

#[derive(Debug, PartialEq)]
pub enum Verdict {
    Auto,
    Ask,
}

// Keep the existing on-disk dollar format. Only the IO boundary handles legacy floats.
#[derive(Serialize, Deserialize)]
struct StoredDay {
    day: String,
    total_usd: f64,
    sites: BTreeMap<String, f64>,
}

#[derive(Default)]
struct Day {
    total: u64,
    sites: BTreeMap<String, u64>,
}

const SCALE: f64 = 1_000_000.0;

fn legacy_units(value: f64) -> Result<u64> {
    let scaled = value * SCALE;
    ensure!(
        scaled >= 0.0 && scaled < (1u64 << 52) as f64 && (scaled - scaled.round()).abs() < 0.0001,
        "invalid spending amount"
    );
    Ok(scaled.round() as u64)
}

pub(crate) fn limit(value: f64) -> Result<u64> {
    ensure!(value.is_finite() && value >= 0.0, "invalid spending limit");
    crate::parse_units(&value.to_string(), 6)?.try_into().map_err(|_| anyhow::anyhow!("spending limit too large"))
}

impl Day {
    fn load(data: &[u8], today: u64) -> Result<Self> {
        let stored: StoredDay = serde_json::from_slice(data)?;
        let date = stored.day.parse::<u64>()?;
        ensure!(date <= today, "spending history is dated in the future");
        let total = legacy_units(stored.total_usd)?;
        let sites: BTreeMap<_, _> =
            stored.sites.into_iter().map(|(k, v)| Ok((k, legacy_units(v)?))).collect::<Result<_>>()?;
        ensure!(sites.values().try_fold(0u64, |s, v| s.checked_add(*v)) == Some(total), "inconsistent spending totals");
        Ok(if date == today { Self { total, sites } } else { Self::default() })
    }

    fn check(&self, site: &str, units: u64, p: &WalletPolicy) -> Result<Verdict> {
        ensure!(units > 0, "payment must be positive");
        ensure!(units <= limit(p.max_payment_usd)?, "over the limit of ${:.2} per payment", p.max_payment_usd);
        ensure!(
            self.total.checked_add(units).context("amount overflow")? <= limit(p.daily_limit_usd)?,
            "over today's limit of ${:.2}",
            p.daily_limit_usd
        );
        let spent = self.sites.get(site).copied().unwrap_or(0);
        ensure!(
            spent.checked_add(units).context("amount overflow")? <= limit(p.site_daily_limit_usd)?,
            "over the limit of ${:.2} per site per day",
            p.site_daily_limit_usd
        );
        Ok(if units <= limit(p.auto_pay_up_to_usd)? { Verdict::Auto } else { Verdict::Ask })
    }
}

pub struct Ledger {
    path: PathBuf,
}

fn utc_day() -> Result<u64> {
    Ok(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs() / 86400)
}

impl Ledger {
    pub fn open(path: PathBuf) -> Self {
        Self { path }
    }

    fn transaction<T>(&self, write: bool, op: impl FnOnce(&mut Day, u64) -> Result<T>) -> Result<T> {
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.path.with_extension("lock"))?;
        lock.lock()?;
        let today = utc_day()?;
        let mut day = match fs::read(&self.path) {
            Ok(data) => {
                let day = Day::load(&data, today).context("cannot verify spending history")?;
                // Remember existing 0.1.4 ledgers even before the first new payment.
                if lock.metadata()?.len() == 0 {
                    lock.set_len(1)?;
                    lock.sync_all()?;
                }
                day
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::NotFound
                    && lock.metadata()?.len() == 0
                    && !self.path.is_symlink() =>
            {
                Day::default()
            }
            Err(e) => return Err(e).context("cannot read spending history"),
        };
        let result = op(&mut day, today)?;
        if write {
            let stored = StoredDay {
                day: today.to_string(),
                total_usd: day.total as f64 / SCALE,
                sites: day.sites.iter().map(|(s, u)| (s.clone(), *u as f64 / SCALE)).collect(),
            };
            let bytes = serde_json::to_vec_pretty(&stored)?;
            let verified = Day::load(&bytes, today)?;
            ensure!(verified.total == day.total && verified.sites == day.sites, "cannot store exact spending totals");
            let dir = self.path.parent().context("missing ledger directory")?;
            let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
            std::io::Write::write_all(&mut tmp, &bytes)?;
            tmp.as_file().sync_all()?;
            // Once initialized, a missing ledger must never look like a fresh wallet.
            if lock.metadata()?.len() == 0 {
                lock.set_len(1)?;
                lock.sync_all()?;
            }
            tmp.persist(&self.path)?;
            #[cfg(unix)]
            File::open(dir)?.sync_all()?;
        }
        Ok(result)
    }

    pub fn spent_today(&self) -> Result<f64> {
        self.transaction(false, |day, _| Ok(day.total as f64 / SCALE))
    }
    pub fn check(&self, site: &str, units: u64, p: &WalletPolicy) -> Result<Verdict> {
        self.transaction(false, |day, _| day.check(site, units, p))
    }

    pub fn reserve<'a>(&'a self, site: &'a str, units: u64, p: &WalletPolicy) -> Result<Reservation<'a>> {
        let date = self.transaction(true, |day, date| {
            day.check(site, units, p)?;
            day.total += units;
            *day.sites.entry(site.to_owned()).or_default() += units;
            Ok(date)
        })?;
        Ok(Reservation { ledger: self, site, units, date, held: true })
    }
}

/// Drop releases a reservation only while no payment could have left this process.
#[must_use]
pub struct Reservation<'a> {
    ledger: &'a Ledger,
    site: &'a str,
    units: u64,
    date: u64,
    held: bool,
}
impl Reservation<'_> {
    pub fn commit(mut self) -> Result<()> {
        ensure!(utc_day()? == self.date, "spending reservation expired at UTC midnight, payment withheld");
        self.held = false;
        Ok(())
    }
}
impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if !self.held {
            return;
        }
        if let Err(e) = self.ledger.transaction(true, |day, date| {
            if self.date == date {
                let site = day.sites.get_mut(self.site).context("missing site reservation")?;
                *site = site.checked_sub(self.units).context("invalid site reservation")?;
                day.total = day.total.checked_sub(self.units).context("invalid total reservation")?;
            }
            Ok(())
        }) {
            eprintln!("b4ai: could not release spending reservation, check spending history: {e:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn policy() -> WalletPolicy {
        WalletPolicy {
            auto_pay_up_to_usd: 0.1,
            max_payment_usd: 1.0,
            daily_limit_usd: 2.0,
            site_daily_limit_usd: 1.5,
            ..Default::default()
        }
    }

    #[test]
    fn holds_release_on_early_return_and_survive_submission() {
        let dir = tempfile::tempdir().unwrap();
        let l = Ledger::open(dir.path().join("spending.json"));
        let other = Ledger::open(l.path.clone());
        let p = policy();
        assert_eq!(l.check("a", 100_000, &p).unwrap(), Verdict::Auto);
        assert_eq!(l.check("a", 100_001, &p).unwrap(), Verdict::Ask);
        assert!(l.check("a", 1_000_001, &p).is_err());
        let hold = l.reserve("a", 1_000_000, &p).unwrap();
        assert!(other.reserve("a", 500_001, &p).is_err());
        other.reserve("b", 1_000_000, &p).unwrap().commit().unwrap();
        assert!(other.reserve("c", 1, &p).is_err());
        drop(hold);
        assert_eq!(l.spent_today().unwrap(), 1.0);
        assert!(l.reserve("a", 1_000_000, &p).is_ok());
        fs::remove_file(&l.path).unwrap();
        assert!(l.reserve("a", 1, &p).is_err());
    }

    #[test]
    fn legacy_roundoff_and_rollover() {
        let data = br#"{"day":"10","total_usd":0.30000000000000004,"sites":{"a":0.1,"b":0.2}}"#;
        assert_eq!(Day::load(data, 10).unwrap().total, 300_000);
        assert_eq!(Day::load(data, 11).unwrap().total, 0);
        assert!(Day::load(data, 9).is_err());
        assert!(Day::load(br#"{"day":"10","total_usd":0,"sites":{"a":1}}"#, 10).is_err());
    }

    #[test]
    fn corrupt_or_inaccessible_history_refuses_spending() {
        let dir = tempfile::tempdir().unwrap();
        let l = Ledger::open(dir.path().join("spending.json"));
        fs::write(&l.path, "{").unwrap();
        assert!(l.reserve("a", 1, &policy()).is_err());
        assert_eq!(fs::read(&l.path).unwrap(), b"{");
        fs::remove_file(&l.path).unwrap();
        fs::create_dir(&l.path).unwrap();
        assert!(l.reserve("a", 1, &policy()).is_err());
        let blocked = Ledger::open(dir.path().join("missing/spending.json"));
        assert!(blocked.reserve("a", 1, &policy()).is_err());
    }

    #[test]
    fn rollover_does_not_debit_or_refund_a_new_day() {
        let dir = tempfile::tempdir().unwrap();
        let ledger = Ledger::open(dir.path().join("spending.json"));
        let mut old = ledger.reserve("a", 1, &policy()).unwrap();
        old.date -= 1;
        assert!(old.commit().is_err());
        assert_eq!(ledger.spent_today().unwrap(), 0.000001);
    }

    #[test]
    fn existing_ledger_cannot_disappear_after_a_check() {
        let dir = tempfile::tempdir().unwrap();
        let ledger = Ledger::open(dir.path().join("spending.json"));
        let day = StoredDay {
            day: utc_day().unwrap().to_string(),
            total_usd: 0.3,
            sites: BTreeMap::from([("a".into(), 0.3)]),
        };
        fs::write(&ledger.path, serde_json::to_vec(&day).unwrap()).unwrap();
        assert_eq!(ledger.spent_today().unwrap(), 0.3);
        fs::remove_file(&ledger.path).unwrap();
        assert!(ledger.reserve("a", 1, &policy()).is_err());
    }

    #[test]
    fn concurrent_sessions_share_one_limit() {
        let dir = tempfile::tempdir().unwrap();
        let start = std::sync::Barrier::new(4);
        std::thread::scope(|s| {
            let workers: Vec<_> = (0..4)
                .map(|_| {
                    s.spawn(|| {
                        let ledger = Ledger::open(dir.path().join("spending.json"));
                        start.wait();
                        ledger.reserve("a", 500_000, &policy()).and_then(Reservation::commit).is_ok()
                    })
                })
                .collect();
            assert_eq!(workers.into_iter().map(|t| t.join().unwrap() as usize).sum::<usize>(), 3);
        });
    }
}
