//! `b4ai logins ...`: saving the logins the agent may use. Passwords are
//! typed here, by the person, and never shown again.

use anyhow::{Context, Result, bail};
use b4ai_vault::{Login, NewKey, Unlocked, Vault};
use clap::Subcommand;
use zeroize::Zeroizing;

use crate::BrowserArgs;

#[derive(Subcommand)]
pub enum LoginsAction {
    /// Save a login (or replace the one saved for that site). The password
    /// is typed without echo, or read from $B4AI_LOGIN_PASSWORD.
    Add {
        /// The site, e.g. github.com (it also covers subdomains).
        site: String,
        /// Username or email (asked if left out).
        #[arg(long)]
        username: Option<String>,
        /// Also save the two-step key, so b4AI can type one-time codes
        /// (asked without echo, or read from $B4AI_LOGIN_TOTP).
        #[arg(long)]
        code: bool,
    },
    /// List saved logins (never the passwords), and which ones the agent may use.
    List,
    /// Remove the login saved for a site.
    Remove { site: String },
    /// Delete every saved login and the vault's key.
    Forget {
        /// Confirm.
        #[arg(long)]
        yes: bool,
    },
}

pub fn run(b: &BrowserArgs, action: LoginsAction) -> Result<()> {
    let vault = Vault::open()?;
    match action {
        LoginsAction::Add { site, username, code } => {
            let site = b4ai_vault::site_of(&site)?;
            let (mut open, new) = if vault.exists() { (unlock(&vault)?, false) } else { (create(&vault)?, true) };
            let username = match username {
                Some(u) => u,
                None => ask_line(&format!("Username or email for {site}: "))?,
            };
            let password = secret("B4AI_LOGIN_PASSWORD", &format!("Password for {site} (not shown): "))?;
            let totp = if code {
                Some(secret("B4AI_LOGIN_TOTP", "Two-step key (the text or otpauth:// link the site showed): ")?)
            } else {
                None
            };
            let login = Login::new(&site, &username, &password, totp.as_deref().map(|s| s.as_str()))?;
            let replaced = open.add(login);
            open.save()?;
            say!(
                "{} the login for {site} ({username}){}",
                if replaced { "replaced" } else { "saved" },
                if code { ", with its two-step key" } else { "" }
            );
            if new {
                say!("{}", where_key(&vault));
            }
            if !b.policy()?.logins.allows(&site) {
                say!("note: the policy file doesn't let the agent use it yet (add it to [logins] allow)");
            } else {
                say!("the agent can now log in to {site} with browser_login; you are asked first each time");
            }
        }
        LoginsAction::List => {
            if !vault.exists() {
                say!("no saved logins (add one with `b4ai logins add <site>`)");
                return Ok(());
            }
            let open = unlock(&vault)?;
            let policy = b.policy()?;
            if open.logins().is_empty() {
                say!("no saved logins (add one with `b4ai logins add <site>`)");
            }
            for l in open.logins() {
                let may = if policy.logins.allows(&l.site) { "agent may use" } else { "agent may not use" };
                let code = if l.has_code() { " · two-step codes" } else { "" };
                say!("{:<28} {:<32} {may}{code}", l.site, l.username);
            }
            say!("{}", where_key(&vault));
        }
        LoginsAction::Remove { site } => {
            let mut open = unlock(&vault)?;
            if !open.remove(&site)? {
                bail!("there is no saved login for {site}");
            }
            open.save()?;
            say!("removed the login for {}", b4ai_vault::site_of(&site)?);
        }
        LoginsAction::Forget { yes } => {
            if !yes {
                bail!("this deletes every saved login; run again with --yes to confirm");
            }
            vault.destroy()?;
            say!("deleted every saved login and the vault's key");
        }
    }
    Ok(())
}

fn unlock(vault: &Vault) -> Result<Unlocked> {
    vault.unlock(b4ai_vault::passphrase)
}

/// A new vault: its key in the keychain, or a passphrase where there is no
/// keychain (or when $B4AI_VAULT_PASSPHRASE is set).
fn create(vault: &Vault) -> Result<Unlocked> {
    if std::env::var_os("B4AI_VAULT_PASSPHRASE").is_some() {
        return vault.create(NewKey::Passphrase(b4ai_vault::new_passphrase()?));
    }
    match vault.create(NewKey::Keychain) {
        Ok(v) => Ok(v),
        Err(e) => {
            eprintln!("the system keychain isn't available ({e:#}); the saved logins will be locked with a passphrase");
            vault.create(NewKey::Passphrase(b4ai_vault::new_passphrase()?))
        }
    }
}

fn where_key(vault: &Vault) -> String {
    let how = match vault.uses_keychain() {
        Ok(true) => "its key is in the system keychain",
        _ => "it is locked with your passphrase (AI apps need B4AI_VAULT_PASSPHRASE in their settings for b4ai)",
    };
    format!("saved logins are encrypted in {}; {how}", vault.dir().display())
}

fn secret(env: &str, prompt: &str) -> Result<Zeroizing<String>> {
    if let Ok(v) = std::env::var(env) {
        return Ok(Zeroizing::new(v));
    }
    let v = Zeroizing::new(rpassword::prompt_password(prompt).context("could not read from the terminal")?);
    if v.is_empty() {
        bail!("nothing was typed");
    }
    Ok(v)
}

fn ask_line(prompt: &str) -> Result<String> {
    use std::io::Write;
    eprint!("{prompt}");
    std::io::stderr().flush().ok();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).context("could not read from the terminal")?;
    Ok(line.trim().to_string())
}
