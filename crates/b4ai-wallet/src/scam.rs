//! Known scam sites and addresses, from public community lists.
//!
//! Downloaded at most once a day and cached; only public lists are fetched,
//! nothing about the user is sent. If the lists can't be loaded the wallet
//! still works, and says so.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;

const SOURCES: &[(&str, &str)] = &[
    ("metamask.json", "https://raw.githubusercontent.com/MetaMask/eth-phishing-detect/main/src/config.json"),
    (
        "scamsniffer-domains.json",
        "https://raw.githubusercontent.com/scamsniffer/scam-database/main/blacklist/domains.json",
    ),
    (
        "scamsniffer-addresses.json",
        "https://raw.githubusercontent.com/scamsniffer/scam-database/main/blacklist/address.json",
    ),
    ("phantom.yaml", "https://raw.githubusercontent.com/phantom/blocklist/master/blocklist.yaml"),
];
const REFRESH_AFTER: Duration = Duration::from_secs(24 * 3600);

#[derive(Default)]
pub struct ScamLists {
    domains: HashSet<String>,
    trusted: HashSet<String>,
    addresses: HashSet<String>,
    pub loaded: bool,
}

impl ScamLists {
    pub async fn load(http: &reqwest::Client) -> Self {
        let Some(dir) = cache_dir() else { return Self::default() };
        let _ = std::fs::create_dir_all(&dir);
        for (name, url) in SOURCES {
            let path = dir.join(name);
            let fresh = std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|a| a < REFRESH_AFTER);
            if fresh {
                continue;
            }
            match http.get(*url).timeout(Duration::from_secs(60)).send().await {
                Ok(r) if r.status().is_success() => {
                    if let Ok(body) = r.bytes().await {
                        let tmp = path.with_extension("part");
                        if std::fs::write(&tmp, &body).is_ok() {
                            let _ = std::fs::rename(tmp, &path);
                        }
                    }
                }
                _ => eprintln!("b4ai: could not update the scam list {name}; using the last copy if any"),
            }
        }
        let read = |name: &str| std::fs::read(dir.join(name)).ok();
        Self::from_sources(
            read("metamask.json").as_deref(),
            read("scamsniffer-domains.json").as_deref(),
            read("scamsniffer-addresses.json").as_deref(),
            read("phantom.yaml").as_deref(),
        )
    }

    pub fn from_sources(
        metamask: Option<&[u8]>,
        domains: Option<&[u8]>,
        addresses: Option<&[u8]>,
        phantom: Option<&[u8]>,
    ) -> Self {
        let mut s = Self::default();
        let strings = |v: &Value| {
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str().map(|s| s.trim().to_lowercase()))
                .collect::<Vec<_>>()
        };
        if let Some(v) = metamask.and_then(|b| serde_json::from_slice::<Value>(b).ok()) {
            s.domains.extend(strings(&v["blacklist"]));
            s.trusted.extend(strings(&v["whitelist"]));
            s.loaded = true;
        }
        if let Some(v) = domains.and_then(|b| serde_json::from_slice::<Value>(b).ok()) {
            s.domains.extend(strings(&v));
            s.loaded = true;
        }
        if let Some(v) = addresses.and_then(|b| serde_json::from_slice::<Value>(b).ok()) {
            s.addresses.extend(strings(&v));
        }
        if let Some(text) = phantom.map(String::from_utf8_lossy) {
            for line in text.lines() {
                if let Some(url) = line.trim().trim_start_matches("- ").strip_prefix("url:") {
                    s.domains.insert(url.trim().trim_matches('"').to_lowercase());
                }
            }
            s.loaded = true;
        }
        s
    }

    /// Why this site is unsafe, if it's on a list (the host or a parent domain).
    pub fn site(&self, host: &str) -> Option<String> {
        let host = host.trim_end_matches('.').to_lowercase();
        if self.trusted.contains(&host) {
            return None;
        }
        let mut h = host.as_str();
        loop {
            if self.domains.contains(h) {
                return Some(format!("{host} is on a list of known crypto scam sites"));
            }
            match h.split_once('.') {
                Some((_, rest)) if rest.contains('.') => h = rest,
                _ => return None,
            }
        }
    }

    pub fn address(&self, a: &str) -> bool {
        let a = a.trim();
        self.addresses.contains(&a.to_lowercase()) || self.addresses.contains(a)
    }
}

fn cache_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("B4AI_CACHE_DIR") {
        return Some(PathBuf::from(d).join("scam"));
    }
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .map(|d| d.join("b4ai").join("scam"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sites_and_addresses() {
        let s = ScamLists::from_sources(
            Some(br#"{"blacklist":["evil-uniswap.com"],"whitelist":["safe.evil-uniswap.com"]}"#),
            Some(br#"["claim-airdrop.xyz"]"#),
            Some(br#"["0xAbC0000000000000000000000000000000000001"]"#),
            Some(b"---\n  - url: phantom-drainer.app\n"),
        );
        assert!(s.site("evil-uniswap.com").is_some());
        assert!(s.site("app.evil-uniswap.com").is_some());
        assert!(s.site("safe.evil-uniswap.com").is_none());
        assert!(s.site("claim-airdrop.xyz").is_some());
        assert!(s.site("phantom-drainer.app").is_some());
        assert!(s.site("uniswap.org").is_none());
        assert!(s.site("com").is_none());
        assert!(s.address("0xabc0000000000000000000000000000000000001"));
    }
}
