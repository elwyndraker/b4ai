//! An encrypted, local-only record of what the agent did.
//!
//! Each entry is one line: base64(nonce ‖ ChaCha20-Poly1305 ciphertext of a
//! JSON entry). One file per UTC day; files older than `keep_days` are
//! deleted when the log is opened. Entries hold the action, the site and the
//! outcome, never page content or typed text.
//!
//! The key is a random 32-byte file readable only by the user. (Phase 3
//! moves keys into the operating system's keychain.)

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use chacha20poly1305::aead::Aead;
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    /// Seconds since 1970-01-01 UTC.
    pub time: u64,
    pub session: String,
    pub action: String,
    pub site: String,
    /// done, failed, approved, denied, blocked...
    pub outcome: String,
    #[serde(default)]
    pub detail: String,
}

impl Entry {
    pub fn line(&self) -> String {
        let (y, m, d) = civil_date(self.time / 86_400);
        let s = self.time % 86_400;
        let mut line = format!(
            "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}  {}  {:<9} {}  {}",
            s / 3600,
            s / 60 % 60,
            s % 60,
            self.session,
            self.outcome,
            self.site,
            self.action
        );
        if !self.detail.is_empty() {
            line.push_str(&format!("  ({})", self.detail));
        }
        line
    }
}

pub struct AuditLog {
    dir: PathBuf,
    cipher: ChaCha20Poly1305,
    session: String,
}

impl AuditLog {
    /// Open the log in the user's data directory, creating the key if needed.
    pub fn open(keep_days: u32) -> Result<Self> {
        let dir = crate::data_dir().context("cannot find a data directory (set B4AI_DATA_DIR)")?.join("audit");
        let key =
            crate::config_dir().context("cannot find a config directory (set B4AI_CONFIG_DIR)")?.join("audit.key");
        Self::open_in(&dir, &key, keep_days)
    }

    pub fn open_in(dir: &Path, key_file: &Path, keep_days: u32) -> Result<Self> {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        restrict_dir(dir);
        let key = load_or_create_key(key_file)?;
        let cipher = ChaCha20Poly1305::new_from_slice(&key).map_err(|_| anyhow!("bad audit key"))?;
        let mut id = [0u8; 3];
        getrandom::fill(&mut id).map_err(|e| anyhow!("no randomness: {e}"))?;
        let log = Self { dir: dir.to_path_buf(), cipher, session: id.iter().map(|b| format!("{b:02x}")).collect() };
        log.prune(keep_days);
        Ok(log)
    }

    pub fn session(&self) -> &str {
        &self.session
    }

    pub fn record(&self, action: &str, site: &str, outcome: &str, detail: &str) -> Result<()> {
        let entry = Entry {
            time: now(),
            session: self.session.clone(),
            action: action.into(),
            site: site.into(),
            outcome: outcome.into(),
            detail: detail.into(),
        };
        let mut nonce = [0u8; 12];
        getrandom::fill(&mut nonce).map_err(|e| anyhow!("no randomness: {e}"))?;
        let plain = serde_json::to_vec(&entry)?;
        let sealed =
            self.cipher.encrypt(&Nonce::from(nonce), plain.as_slice()).map_err(|_| anyhow!("encryption failed"))?;
        let mut blob = nonce.to_vec();
        blob.extend(sealed);
        let path = self.dir.join(format!("{}.log", day_name(entry.time)));
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&path)?;
        restrict_file(&path);
        writeln!(f, "{}", B64.encode(blob))?;
        Ok(())
    }

    /// Entries from the last `days` days, oldest first. Lines that don't
    /// decrypt (tampered, or written with another key) are counted, not shown.
    pub fn read(&self, days: u32) -> Result<(Vec<Entry>, usize)> {
        let oldest = day_name(now().saturating_sub(u64::from(days.saturating_sub(1)) * 86_400));
        let mut files: Vec<PathBuf> = std::fs::read_dir(&self.dir)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "log"))
            .filter(|p| p.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s >= oldest.as_str()))
            .collect();
        files.sort();
        let (mut entries, mut bad) = (vec![], 0);
        for f in files {
            for line in std::fs::read_to_string(&f)?.lines().filter(|l| !l.is_empty()) {
                match self.open_line(line) {
                    Some(e) => entries.push(e),
                    None => bad += 1,
                }
            }
        }
        Ok((entries, bad))
    }

    fn open_line(&self, line: &str) -> Option<Entry> {
        let blob = B64.decode(line).ok()?;
        if blob.len() < 12 {
            return None;
        }
        let nonce: [u8; 12] = blob[..12].try_into().ok()?;
        let plain = self.cipher.decrypt(&Nonce::from(nonce), &blob[12..]).ok()?;
        serde_json::from_slice(&plain).ok()
    }

    fn prune(&self, keep_days: u32) {
        let oldest = day_name(now().saturating_sub(u64::from(keep_days) * 86_400));
        for e in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let p = e.path();
            let old = p.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s < oldest.as_str());
            if old && p.extension().is_some_and(|x| x == "log") {
                let _ = std::fs::remove_file(p);
            }
        }
    }

    /// Delete every log file and the key.
    pub fn wipe() -> Result<usize> {
        let dir = crate::data_dir().context("no data directory")?.join("audit");
        let key = crate::config_dir().context("no config directory")?.join("audit.key");
        Self::wipe_in(&dir, &key)
    }

    pub fn wipe_in(dir: &Path, key_file: &Path) -> Result<usize> {
        let mut n = 0;
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if e.path().extension().is_some_and(|x| x == "log") {
                std::fs::remove_file(e.path())?;
                n += 1;
            }
        }
        let _ = std::fs::remove_file(key_file);
        Ok(n)
    }
}

fn load_or_create_key(path: &Path) -> Result<Vec<u8>> {
    if let Ok(k) = std::fs::read(path) {
        anyhow::ensure!(k.len() == 32, "{} is not a valid key", path.display());
        return Ok(k);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut key = [0u8; 32];
    getrandom::fill(&mut key).map_err(|e| anyhow!("no randomness: {e}"))?;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path).with_context(|| format!("creating {}", path.display()))?.write_all(&key)?;
    Ok(key.to_vec())
}

fn restrict_dir(_dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(_dir, std::fs::Permissions::from_mode(0o700));
    }
}

fn restrict_file(_path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(_path, std::fs::Permissions::from_mode(0o600));
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn day_name(secs: u64) -> String {
    let (y, m, d) = civil_date(secs / 86_400);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Days since 1970-01-01 to (year, month, day). Howard Hinnant's algorithm.
fn civil_date(days: u64) -> (i64, u32, u32) {
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(civil_date(0), (1970, 1, 1));
        assert_eq!(civil_date(20_422), (2025, 11, 30));
        assert_eq!(civil_date(11_016), (2000, 2, 29));
    }

    #[test]
    fn roundtrip_encrypted_and_unreadable_without_key() {
        let tmp = tempdir();
        let (dir, key) = (tmp.join("audit"), tmp.join("audit.key"));
        let log = AuditLog::open_in(&dir, &key, 30).unwrap();
        log.record("clicked [6] Place order", "shop.example", "approved", "payment").unwrap();
        log.record("opened shop.example/cart", "shop.example", "done", "").unwrap();

        let (entries, bad) = log.read(1).unwrap();
        assert_eq!((entries.len(), bad), (2, 0));
        assert_eq!(entries[0].outcome, "approved");
        assert!(entries[0].line().contains("approved  shop.example  clicked [6] Place order  (payment)"));

        // The file on disk does not contain the plain text.
        let raw: String =
            std::fs::read_dir(&dir).unwrap().flatten().map(|e| std::fs::read_to_string(e.path()).unwrap()).collect();
        assert!(!raw.contains("shop.example") && !raw.contains("Place order"));

        // A different key cannot read it.
        let other = AuditLog::open_in(&dir, &tmp.join("other.key"), 30).unwrap();
        assert_eq!(other.read(1).unwrap(), (vec![], 2));

        assert_eq!(AuditLog::wipe_in(&dir, &key).unwrap(), 1);
        assert!(!key.exists());
        let _ = std::fs::remove_dir_all(tmp);
    }

    #[test]
    fn old_files_are_deleted() {
        let tmp = tempdir();
        let dir = tmp.join("audit");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("2001-01-01.log"), "x\n").unwrap();
        let _log = AuditLog::open_in(&dir, &tmp.join("k"), 30).unwrap();
        assert!(!dir.join("2001-01-01.log").exists());
        let _ = std::fs::remove_dir_all(tmp);
    }

    fn tempdir() -> PathBuf {
        let mut r = [0u8; 8];
        getrandom::fill(&mut r).unwrap();
        let p = std::env::temp_dir()
            .join(format!("b4ai-audit-test-{}", r.iter().map(|b| format!("{b:02x}")).collect::<String>()));
        std::fs::create_dir_all(&p).unwrap();
        p
    }
}
