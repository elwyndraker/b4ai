//! Blocks ads, trackers and cookie banners with Brave's adblock engine and
//! community filter lists (the same lists uBlock Origin and Brave use).
//!
//! Lists are downloaded once, cached on disk and refreshed every few days.
//! Downloading them is the only network traffic this crate makes; no data
//! about the user or the pages they visit is sent anywhere.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request;
use anyhow::{Context, Result};

/// Filter lists we use, as (cache file name, URL).
pub const LISTS: &[(&str, &str)] = &[
    ("easylist.txt", "https://easylist.to/easylist/easylist.txt"),
    ("easyprivacy.txt", "https://easylist.to/easylist/easyprivacy.txt"),
    ("cookies.txt", "https://secure.fanboy.co.nz/fanboy-cookiemonster.txt"),
];

const REFRESH_AFTER: Duration = Duration::from_secs(4 * 24 * 3600);
const ENGINE_FILE: &str = "engine.dat";

pub struct Blocker {
    engine: Engine,
}

/// Selectors to hide on one page.
pub struct PageRules {
    pub hide: Vec<String>,
    /// Class/id selectors that must not be hidden by generic rules.
    pub exceptions: Vec<String>,
    /// The page opted out of generic cosmetic rules.
    pub generic_hide: bool,
}

impl Blocker {
    /// Load the engine from the cache, downloading or refreshing lists as needed.
    pub async fn load() -> Result<Self> {
        Self::load_from(&cache_dir()?).await
    }

    pub async fn load_from(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        let stale: Vec<_> = LISTS.iter().filter(|(name, _)| !is_fresh(&dir.join(name))).collect();
        let mut downloaded = false;
        if !stale.is_empty() {
            let client =
                reqwest::Client::builder().user_agent("b4ai-blocklist").timeout(Duration::from_secs(30)).build()?;
            let results =
                futures_join(stale.iter().map(|(name, url)| download(client.clone(), url, dir.join(name)))).await;
            for ((name, _), r) in stale.iter().zip(results) {
                match r {
                    Ok(()) => downloaded = true,
                    // Keep using an older copy if there is one.
                    Err(e) => eprintln!("b4ai: could not update filter list {name}: {e:#}"),
                }
            }
        }

        let engine_path = dir.join(ENGINE_FILE);
        if !downloaded
            && is_fresh(&engine_path)
            && newer_than_lists(&engine_path, dir)
            && let Ok(bytes) = std::fs::read(&engine_path)
        {
            let mut engine = Engine::default();
            if engine.deserialize(&bytes).is_ok() {
                return Ok(Self { engine });
            }
        }

        let mut set = FilterSet::new(false);
        let mut any = false;
        for (name, _) in LISTS {
            if let Ok(text) = std::fs::read_to_string(dir.join(name)) {
                set.add_filter_list(text, ParseOptions::default());
                any = true;
            }
        }
        anyhow::ensure!(any, "no filter lists available (offline and nothing cached)");
        let engine = Engine::new_with_filter_set(set);
        let _ = std::fs::write(&engine_path, engine.serialize());
        Ok(Self { engine })
    }

    /// Build an engine from rules given directly (used in tests).
    pub fn from_rules(rules: &str) -> Self {
        let mut set = FilterSet::new(false);
        set.add_filter_list(rules.to_string(), ParseOptions::default());
        Self { engine: Engine::new_with_filter_set(set) }
    }

    /// Should this request be blocked? `cdp_type` is the CDP resource type
    /// (`Script`, `Image`, `XHR`...). Top-level documents are never blocked.
    pub fn should_block(&self, url: &str, source_url: &str, cdp_type: &str, is_main_document: bool) -> bool {
        if is_main_document || !(url.starts_with("http://") || url.starts_with("https://")) {
            return false;
        }
        let kind = match cdp_type {
            "Document" => "subdocument",
            "Stylesheet" => "stylesheet",
            "Image" => "image",
            "Media" => "media",
            "Font" => "font",
            "Script" => "script",
            "XHR" => "xmlhttprequest",
            "Fetch" => "fetch",
            "WebSocket" => "websocket",
            "Ping" => "ping",
            _ => "other",
        };
        let source = if source_url.starts_with("http") { source_url } else { url };
        match Request::new(url, source, kind, "GET") {
            Ok(req) => {
                let r = self.engine.check_network_request(&req);
                r.filter.is_some() && (r.exception.is_none() || r.important)
            }
            Err(_) => false,
        }
    }

    /// Element-hiding rules specific to the page's site.
    pub fn page_rules(&self, url: &str) -> PageRules {
        let r = self.engine.url_cosmetic_resources(url);
        PageRules {
            hide: r.hide_selectors.into_iter().collect(),
            exceptions: r.exceptions.into_iter().collect(),
            generic_hide: r.generichide,
        }
    }

    /// Generic hiding rules that apply to the given classes and ids found on a page.
    pub fn generic_rules(&self, classes: &[String], ids: &[String], exceptions: &[String]) -> Vec<String> {
        self.engine.hidden_class_id_selectors(classes, ids, &exceptions.iter().cloned().collect())
    }
}

/// Count readable, fresh local filter lists without fetching or writing anything.
pub fn cached_lists() -> Result<usize> {
    let dir = cache_dir()?;
    Ok(LISTS
        .iter()
        .filter(|(name, _)| {
            let path = dir.join(name);
            is_fresh(&path) && path.is_file() && std::fs::File::open(path).is_ok()
        })
        .count())
}

fn cache_dir() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("B4AI_CACHE_DIR") {
        return Ok(PathBuf::from(dir).join("filters"));
    }
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .context("cannot find a cache directory (set B4AI_CACHE_DIR)")?;
    Ok(base.join("b4ai").join("filters"))
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn is_fresh(path: &Path) -> bool {
    modified(path).and_then(|t| t.elapsed().ok()).is_some_and(|age| age < REFRESH_AFTER)
}

fn newer_than_lists(engine: &Path, dir: &Path) -> bool {
    let Some(built) = modified(engine) else { return false };
    LISTS.iter().all(|(name, _)| modified(&dir.join(name)).is_none_or(|t| t <= built))
}

async fn download(client: reqwest::Client, url: &'static str, dest: PathBuf) -> Result<()> {
    let text = client.get(url).send().await?.error_for_status()?.text().await?;
    anyhow::ensure!(text.lines().count() > 100, "list looks empty or broken");
    let tmp = dest.with_extension("part");
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, dest)?;
    Ok(())
}

/// Run futures concurrently and collect their results in order.
async fn futures_join<F>(futs: impl Iterator<Item = F>) -> Vec<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let handles: Vec<_> = futs.map(tokio::spawn).collect();
    let mut out = Vec::with_capacity(handles.len());
    for h in handles {
        out.push(h.await.expect("download task panicked"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn _engine_is_shareable() {
        fn check<T: Send + Sync>() {}
        check::<Blocker>();
    }

    #[test]
    fn blocks_matching_requests_but_never_the_page() {
        let b = Blocker::from_rules("||ads.example.com^\n##.cookie-banner\nnews.example##.promo");
        assert!(b.should_block("https://ads.example.com/x.js", "https://news.example/", "Script", false));
        assert!(!b.should_block("https://cdn.example.org/app.js", "https://news.example/", "Script", false));
        assert!(!b.should_block("https://ads.example.com/", "https://ads.example.com/", "Document", true));
        let rules = b.page_rules("https://news.example/story");
        assert!(rules.hide.iter().any(|s| s == ".promo"));
        let generic = b.generic_rules(&["cookie-banner".into()], &[], &rules.exceptions);
        assert!(generic.iter().any(|s| s == ".cookie-banner"));
    }
}

#[cfg(test)]
mod real_lists {
    use super::*;

    /// Uses the real cached lists; run with `cargo test -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn generic_rules_from_real_lists() {
        let b = Blocker::load().await.unwrap();
        let rules = b.page_rules("http://127.0.0.1:8765/features.html");
        println!("hide={} exceptions={} generichide={}", rules.hide.len(), rules.exceptions.len(), rules.generic_hide);
        let g = b.generic_rules(&["ad_banner".into(), "cookie-notice".into()], &[], &rules.exceptions);
        println!("generic: {g:?}");
        let r = b.page_rules("https://www.bbc.com/news");
        println!("bbc hide={}", r.hide.len());
    }
}
