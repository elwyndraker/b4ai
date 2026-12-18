//! Which sites the agent may open.

use serde::Deserialize;

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct DomainRules {
    /// When not empty, the agent may only open these sites (and their
    /// subdomains): "example.com" allows example.com and shop.example.com.
    pub allow: Vec<String>,
    /// Sites the agent may never open (and their subdomains).
    pub block: Vec<String>,
}

impl DomainRules {
    pub fn is_empty(&self) -> bool {
        self.allow.is_empty() && self.block.is_empty()
    }

    /// `Err(reason)` when the URL may not be opened as a page.
    pub fn check(&self, url: &str) -> Result<(), String> {
        let Some(host) = host_of(url) else {
            // Non-web URLs: about:blank is always fine; data:, file: and
            // javascript: pages are not allowed once an allowlist is set.
            return if self.allow.is_empty() || url.trim() == "about:blank" {
                Ok(())
            } else {
                Err(format!("{} is not a website on the allowed list", url.split(':').next().unwrap_or(url)))
            };
        };
        if let Some(rule) = self.block.iter().find(|r| matches(&host, r)) {
            return Err(format!("{host} is blocked ({rule} is on the block list)"));
        }
        if !self.allow.is_empty() && !self.allow.iter().any(|r| matches(&host, r)) {
            return Err(format!("{host} is not on the allowed list"));
        }
        Ok(())
    }

    pub fn is_allowlisted(&self, host: &str) -> bool {
        self.allow.iter().any(|r| matches(host, r))
    }
}

/// `host` is `rule` or a subdomain of it ("shop.example.com" matches
/// "example.com"). A leading "*." in the rule means the same.
pub fn host_matches(host: &str, rule: &str) -> bool {
    matches(host, rule)
}

/// `host` is `rule` or a subdomain of it. A leading "*." in the rule is
/// accepted and means the same.
fn matches(host: &str, rule: &str) -> bool {
    let rule = rule.trim().trim_start_matches("*.").trim_end_matches('.').to_ascii_lowercase();
    !rule.is_empty() && (host == rule || host.ends_with(&format!(".{rule}")))
}

/// The lowercase host of an http(s) or ws(s) URL, without port or user info.
pub fn host_of(url: &str) -> Option<String> {
    let url = url.trim();
    let (scheme, rest) = url.split_once("://")?;
    if !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https" | "ws" | "wss") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit('@').next()?;
    let host =
        if let Some(v6) = host_port.strip_prefix('[') { v6.split(']').next()? } else { host_port.split(':').next()? };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts() {
        assert_eq!(host_of("https://User:pw@Shop.Example.com:8443/a?b#c").as_deref(), Some("shop.example.com"));
        assert_eq!(host_of("http://[::1]:3000/").as_deref(), Some("::1"));
        assert_eq!(host_of("about:blank"), None);
        assert_eq!(host_of("file:///etc/passwd"), None);
    }

    #[test]
    fn allow_and_block() {
        let r = DomainRules {
            allow: vec!["example.com".into(), "*.github.com".into()],
            block: vec!["evil.example.com".into()],
        };
        assert!(r.check("https://example.com/x").is_ok());
        assert!(r.check("https://shop.example.com/").is_ok());
        assert!(r.check("https://api.github.com/").is_ok());
        assert!(r.check("https://evil.example.com/").unwrap_err().contains("blocked"));
        assert!(r.check("https://notexample.com/").unwrap_err().contains("not on the allowed list"));
        assert!(r.check("data:text/html,hi").is_err());
        assert!(r.check("about:blank").is_ok());
        let open = DomainRules::default();
        assert!(open.check("https://anything.org").is_ok() && open.check("file:///tmp/x.html").is_ok());
    }
}
