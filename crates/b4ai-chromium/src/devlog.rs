//! Developer mode: console messages, uncaught errors and failed requests, for
//! agents testing web apps they are building.
//!
//! Console messages need the CDP `Runtime` domain, which anti-bot scripts can
//! detect, so they are collected only in "dev" tabs: a local address
//! (localhost, 127.0.0.1, a private network) or `Config::dev`. Failed
//! requests come from network events we watch anyway, so they are recorded in
//! every tab, but only reported unprompted in dev tabs.

use std::collections::VecDeque;
use std::net::IpAddr;

use serde_json::Value;

/// Most entries kept per tab; older ones are dropped and counted.
const MAX_ENTRIES: usize = 300;
/// Longest text kept for one entry.
const MAX_TEXT: usize = 600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Error,
    Warning,
    Info,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Console,
    Request,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub kind: Kind,
    pub level: Level,
    pub text: String,
    /// Where it came from: `app.js:12` for console lines, the resource type
    /// for requests.
    pub source: String,
}

#[derive(Default)]
pub struct DevLog {
    pub entries: VecDeque<Entry>,
    pub dropped: usize,
    /// Problems (console errors and failed requests) ever recorded, and how
    /// many of them the agent has already been told about.
    pub problems: usize,
    pub reported: usize,
}

impl DevLog {
    pub fn push(&mut self, e: Entry) {
        if e.level == Level::Error {
            self.problems += 1;
        }
        if self.entries.len() == MAX_ENTRIES {
            self.entries.pop_front();
            self.dropped += 1;
        }
        self.entries.push_back(e);
    }

    pub fn clear(&mut self) {
        *self = DevLog::default();
    }

    /// "2 console errors, 1 failed request" for problems not yet reported;
    /// marks them reported.
    pub fn take_new_problems(&mut self) -> Option<String> {
        let new = self.problems - self.reported;
        if new == 0 {
            return None;
        }
        self.reported = self.problems;
        let recent: Vec<&Entry> = self.entries.iter().rev().filter(|e| e.level == Level::Error).take(new).collect();
        let console = recent.iter().filter(|e| e.kind == Kind::Console).count();
        let requests = recent.iter().filter(|e| e.kind == Kind::Request).count();
        let mut parts = vec![];
        if console > 0 {
            parts.push(format!("{console} console error{} (browser_console)", plural(console)));
        }
        if requests > 0 {
            parts.push(format!("{requests} failed request{} (browser_requests)", plural(requests)));
        }
        (!parts.is_empty()).then(|| format!("the page reported {}", parts.join(" and ")))
    }

    /// Console messages at `min` level or above, oldest first.
    pub fn console_report(&self, min: Level, dev: bool) -> String {
        if !dev {
            return "Console messages are collected on local addresses (localhost, 127.0.0.1, private networks). \
                    Start b4AI with --dev to collect them on other sites."
                .into();
        }
        let lines: Vec<String> = self
            .entries
            .iter()
            .filter(|e| e.kind == Kind::Console && rank(e.level) <= rank(min))
            .map(|e| {
                let at = if e.source.is_empty() { String::new() } else { format!("  ({})", e.source) };
                format!("{:<7} {}{at}", level_name(e.level), e.text)
            })
            .collect();
        let what = match min {
            Level::Error => "console errors",
            Level::Warning => "console errors and warnings",
            Level::Info => "console messages",
        };
        let mut out = if lines.is_empty() {
            format!("No {what} since the page was opened.")
        } else {
            let mut title = what.to_string();
            title[..1].make_ascii_uppercase();
            format!("{title} since the page was opened ({}):\n{}", lines.len(), lines.join("\n"))
        };
        if self.dropped > 0 {
            out.push_str(&format!("\n({} older entries were dropped)", self.dropped));
        }
        out
    }

    /// Requests that failed, plus how many b4AI blocked itself.
    pub fn requests_report(&self, blocked: usize) -> String {
        let lines: Vec<String> = self
            .entries
            .iter()
            .filter(|e| e.kind == Kind::Request)
            .map(|e| if e.source.is_empty() { e.text.clone() } else { format!("{}  ({})", e.text, e.source) })
            .collect();
        let mut out = if lines.is_empty() {
            "No failed requests since the page was opened.".to_string()
        } else {
            format!(
                "{} failed request{} since the page was opened:\n{}",
                lines.len(),
                plural(lines.len()),
                lines.join("\n")
            )
        };
        if blocked > 0 {
            out.push_str(&format!(
                "\n{blocked} request{} blocked by b4AI itself (ads, trackers or domain rules); start b4AI with --no-block to allow ads and trackers.",
                plural(blocked)
            ));
        }
        out
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

fn rank(l: Level) -> u8 {
    match l {
        Level::Error => 0,
        Level::Warning => 1,
        Level::Info => 2,
    }
}

fn level_name(l: Level) -> &'static str {
    match l {
        Level::Error => "error",
        Level::Warning => "warning",
        Level::Info => "log",
    }
}

fn clip(s: &str) -> String {
    let s = s.trim();
    if s.chars().count() <= MAX_TEXT {
        return s.to_string();
    }
    let mut out: String = s.chars().take(MAX_TEXT).collect();
    out.push('…');
    out
}

/// `file.js:12` from a URL and a 0-based line number.
fn location(url: &str, line: Option<i64>) -> String {
    let file = url.split(['?', '#']).next().unwrap_or_default().rsplit('/').next().unwrap_or_default();
    match (file.is_empty(), line) {
        (true, _) => String::new(),
        (false, Some(l)) => format!("{file}:{}", l + 1),
        (false, None) => file.to_string(),
    }
}

/// From `Runtime.consoleAPICalled`.
pub fn console_entry(p: &Value) -> Entry {
    let level = match p["type"].as_str().unwrap_or("log") {
        "error" | "assert" => Level::Error,
        "warning" => Level::Warning,
        _ => Level::Info,
    };
    let text = p["args"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| match &a["value"] {
            Value::String(s) => s.clone(),
            Value::Null => a["description"].as_str().or(a["type"].as_str()).unwrap_or_default().to_string(),
            v => v.to_string(),
        })
        .collect::<Vec<_>>()
        .join(" ");
    let frame = &p["stackTrace"]["callFrames"][0];
    Entry {
        kind: Kind::Console,
        level,
        text: clip(&text),
        source: location(frame["url"].as_str().unwrap_or_default(), frame["lineNumber"].as_i64()),
    }
}

/// From `Runtime.exceptionThrown`: an uncaught error.
pub fn exception_entry(p: &Value) -> Entry {
    let d = &p["exceptionDetails"];
    let text = d["exception"]["description"].as_str().or(d["text"].as_str()).unwrap_or("Uncaught error");
    // The description repeats the stack; the first line is the message.
    let first = text.lines().next().unwrap_or_default();
    let text = if first.starts_with("Uncaught") { first.to_string() } else { format!("Uncaught {first}") };
    Entry {
        kind: Kind::Console,
        level: Level::Error,
        text: clip(&text),
        source: location(d["url"].as_str().unwrap_or_default(), d["lineNumber"].as_i64()),
    }
}

/// From `Log.entryAdded`: the browser's own messages (security, deprecation,
/// interventions). Network messages duplicate failed requests and are skipped.
pub fn log_entry(p: &Value) -> Option<Entry> {
    let e = &p["entry"];
    if matches!(e["source"].as_str(), Some("network" | "console-api" | "javascript")) {
        return None;
    }
    let level = match e["level"].as_str()? {
        "error" => Level::Error,
        "warning" => Level::Warning,
        _ => return None,
    };
    Some(Entry {
        kind: Kind::Console,
        level,
        text: clip(e["text"].as_str()?),
        source: location(e["url"].as_str().unwrap_or_default(), e["lineNumber"].as_i64()),
    })
}

/// The browser's own request for `/favicon.ico`. Full Chrome asks for it on
/// every page that names no icon, so a missing one is not the page's error.
pub fn is_default_favicon(url: &str) -> bool {
    let path = url.split_once("://").map_or(url, |(_, rest)| rest.find('/').map_or("", |i| &rest[i..]));
    path.split(['?', '#']).next() == Some("/favicon.ico")
}

/// A request that got an HTTP error status.
pub fn http_error(method: &str, url: &str, status: i64, kind: &str) -> Entry {
    Entry {
        kind: Kind::Request,
        level: Level::Error,
        text: clip(&format!("{status} {method} {url}")),
        source: kind.into(),
    }
}

/// A request that failed at the network level. `None` for ones that were
/// cancelled or blocked by b4AI (counted separately).
pub fn network_failure(method: &str, url: &str, kind: &str, p: &Value) -> Option<Entry> {
    let error = p["errorText"].as_str().unwrap_or("failed");
    if p["canceled"] == true || error.contains("ERR_ABORTED") || error.contains("ERR_BLOCKED_BY_CLIENT") {
        return None;
    }
    if url.starts_with("data:") || url.starts_with("blob:") {
        return None;
    }
    Some(Entry {
        kind: Kind::Request,
        level: Level::Error,
        text: clip(&format!("failed {method} {url}: {error}")),
        source: kind.into(),
    })
}

/// A local address: where web apps under development run.
pub fn is_local(url: &str) -> bool {
    let Some(host) = b4ai_guard::host_of(url) else { return false };
    if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") || host == "0.0.0.0" {
        return true;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        Ok(IpAddr::V6(ip)) => ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00,
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn local_addresses() {
        for url in [
            "http://localhost:3000/",
            "http://app.localhost/",
            "http://127.0.0.1:8080/x",
            "http://[::1]:5173/",
            "http://192.168.1.20/",
            "http://10.0.0.5:3000",
            "http://myapp.local/",
        ] {
            assert!(is_local(url), "{url}");
        }
        for url in ["https://example.com", "https://8.8.8.8/", "about:blank", "http://localhost.evil.com/"] {
            assert!(!is_local(url), "{url}");
        }
    }

    #[test]
    fn console_lines() {
        let e = console_entry(&json!({
            "type": "error",
            "args": [{ "type": "string", "value": "failed to load" }, { "type": "number", "value": 42 },
                     { "type": "object", "description": "Error: boom" }],
            "stackTrace": { "callFrames": [{ "url": "http://localhost:3000/static/app.js?v=3", "lineNumber": 11 }] }
        }));
        assert_eq!(e.level, Level::Error);
        assert_eq!(e.text, "failed to load 42 Error: boom");
        assert_eq!(e.source, "app.js:12");

        let x = exception_entry(&json!({ "exceptionDetails": {
            "text": "Uncaught", "url": "http://localhost:3000/app.js", "lineNumber": 4,
            "exception": { "description": "TypeError: x is undefined\n    at f (app.js:5:3)" } } }));
        assert_eq!(x.text, "Uncaught TypeError: x is undefined");
        assert_eq!(x.source, "app.js:5");

        assert!(log_entry(&json!({ "entry": { "source": "network", "level": "error", "text": "404" } })).is_none());
        assert!(log_entry(&json!({ "entry": { "source": "security", "level": "error", "text": "CSP" } })).is_some());
    }

    #[test]
    fn default_favicon() {
        assert!(is_default_favicon("http://127.0.0.1:8080/favicon.ico"));
        assert!(is_default_favicon("https://app.local/favicon.ico?v=2"));
        assert!(!is_default_favicon("http://localhost/img/favicon.ico"));
        assert!(!is_default_favicon("http://localhost/api/favicon.ico.json"));
        assert!(!is_default_favicon("http://localhost/"));
    }

    #[test]
    fn requests_and_reports() {
        let mut log = DevLog::default();
        log.push(http_error("GET", "http://localhost:3000/api/user", 404, "Fetch"));
        assert!(
            network_failure("GET", "http://x/ad.js", "Script", &json!({ "errorText": "net::ERR_BLOCKED_BY_CLIENT" }))
                .is_none()
        );
        assert!(network_failure("GET", "http://x/", "Document", &json!({ "errorText": "net::ERR_ABORTED" })).is_none());
        log.push(
            network_failure(
                "POST",
                "http://localhost:3000/ws",
                "XHR",
                &json!({ "errorText": "net::ERR_CONNECTION_REFUSED" }),
            )
            .unwrap(),
        );
        log.push(console_entry(&json!({ "type": "warning", "args": [{ "type": "string", "value": "slow" }] })));
        log.push(console_entry(&json!({ "type": "error", "args": [{ "type": "string", "value": "bad" }] })));

        assert_eq!(
            log.take_new_problems().as_deref(),
            Some("the page reported 1 console error (browser_console) and 2 failed requests (browser_requests)")
        );
        assert_eq!(log.take_new_problems(), None);

        let r = log.requests_report(3);
        assert!(r.starts_with("2 failed requests"), "{r}");
        assert!(r.contains("404 GET http://localhost:3000/api/user  (Fetch)"), "{r}");
        assert!(r.contains("failed POST http://localhost:3000/ws: net::ERR_CONNECTION_REFUSED"), "{r}");
        assert!(r.contains("3 requests blocked by b4AI itself"), "{r}");

        let errors = log.console_report(Level::Error, true);
        assert!(
            errors.starts_with("Console errors since the page was opened (1):")
                && errors.contains("error   bad")
                && !errors.contains("slow"),
            "{errors}"
        );
        assert!(log.console_report(Level::Info, true).contains("warning slow"));
        assert!(log.console_report(Level::Info, false).contains("--dev"));
    }

    #[test]
    fn old_entries_are_dropped_and_counted() {
        let mut log = DevLog::default();
        for i in 0..MAX_ENTRIES + 5 {
            log.push(console_entry(
                &json!({ "type": "log", "args": [{ "type": "string", "value": format!("m{i}") }] }),
            ));
        }
        assert_eq!(log.entries.len(), MAX_ENTRIES);
        assert!(log.console_report(Level::Info, true).contains("(5 older entries were dropped)"));
    }
}
