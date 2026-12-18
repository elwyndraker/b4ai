//! Logging in with a saved login: b4AI finds the sign-in fields, types the
//! username, password and (if saved) the one-time code itself, and tells
//! the agent only what happened.

use anyhow::{Context, Result, bail};
use b4ai_core::{Action, Backend, LoginForm};
use b4ai_guard::{Category, Guarded, host_of};

use crate::{Login, Unlocked};

/// Most pages in one sign-in: username, then password, then a code.
const MAX_STEPS: usize = 3;

/// Log in to the site of the current page with the login saved for it.
/// A person is asked first (unless the policy says logins need no
/// approval). Returns what the agent sees: what happened and what changed
/// on the page, never the password.
pub async fn log_in<B: Backend>(g: &mut Guarded<B>, vault: &Unlocked) -> Result<String> {
    let Some(form) = g.session.backend.login_form().await? else {
        bail!("there is no sign-in form on this page. Open the site's sign-in page first, then log in again")
    };
    let host = secure_host(&form)?;
    let Some(login) = vault.find(&host) else {
        let others = vault
            .logins()
            .iter()
            .filter(|l| g.guard.policy.logins.allows(&l.site))
            .map(|l| l.site.as_str())
            .collect::<Vec<_>>();
        let known = if others.is_empty() { "none".to_string() } else { others.join(", ") };
        bail!(
            "the user has no saved login for {host} (saved logins you may use: {known}). \
             Ask the user to log in, or to save one with `b4ai logins add {host}`"
        )
    };
    if !g.guard.policy.logins.allows(&login.site) {
        bail!("not allowed: the user hasn't let this agent use the saved login for {}", login.site);
    }
    if let Err(reason) = g.guard.domains().check(&form.url) {
        bail!("not allowed: {reason}");
    }

    let what = format!("log in to {} (saved login)", login.site);
    let summary = format!("log in to {host} as {} with the saved login", login.username);
    let approval = g.guard.ask(vec![Category::Login], &summary, &host, &what).await?;

    let result = fill(&mut g.session.backend, login, form).await;
    match &result {
        Ok(outcome) => g.guard.record(&what, &host, "done", outcome.short()),
        Err(e) => g.guard.record(&what, &host, "failed", &format!("{e:#}")),
    }
    let outcome = result?;
    let report = g.session.report(&outcome.message(&host, &login.username)).await?;
    if let Some(url) = g.session.current_url().map(String::from) {
        g.guard.visited(&url);
    }
    let mut out = g.guard.filter(&report);
    if let Some(note) = approval {
        out = format!("{note}\n{out}");
    }
    Ok(out)
}

enum Outcome {
    /// The sign-in fields are gone after sending the form.
    Done,
    /// The site shows the password field again: probably a wrong password.
    StillAsks,
    /// The site wants a one-time code and none is saved.
    NeedsCode,
    /// The sign-in went on to another site (single sign-on).
    OtherSite(String),
}

impl Outcome {
    fn short(&self) -> &'static str {
        match self {
            Outcome::Done => "signed in",
            Outcome::StillAsks => "the site asked again",
            Outcome::NeedsCode => "a one-time code is needed",
            Outcome::OtherSite(_) => "continued on another site",
        }
    }

    fn message(&self, host: &str, user: &str) -> String {
        match self {
            Outcome::Done => format!(
                "logged in to {host} as {user} with the saved login (b4AI typed the password; you never see it)"
            ),
            Outcome::StillAsks => format!(
                "filled in the saved login for {host}, but the site still asks for the password: the saved \
                 password may be wrong or out of date. Tell the user; don't try again"
            ),
            Outcome::NeedsCode => format!(
                "filled in the saved login for {host}; the site now asks for a one-time code and none is saved. \
                 Ask the user for the code, then type it with browser_type"
            ),
            Outcome::OtherSite(other) => format!(
                "filled in the saved login for {host}; the sign-in went on to {other}, which this login is not \
                 saved for. Ask the user how to continue"
            ),
        }
    }
}

/// Fill and send each sign-in page in turn: one page with username and
/// password, or a username page then a password page, then possibly a
/// one-time code page.
async fn fill<B: Backend>(backend: &mut B, login: &Login, first: LoginForm) -> Result<Outcome> {
    let mut form = first;
    let (mut sent_user, mut sent_password, mut sent_code) = (false, false, false);
    for _ in 0..MAX_STEPS {
        if let Some(p) = form.password {
            if let Some(u) = form.username.filter(|_| !login.username.is_empty()) {
                type_into(backend, u, &login.username).await?;
                sent_user = true;
            }
            type_into(backend, p, login.password()).await?;
            sent_password = true;
        } else if let Some(c) = form.code {
            if !login.has_code() {
                return Ok(Outcome::NeedsCode);
            }
            if sent_code {
                return Ok(Outcome::StillAsks);
            }
            type_into(backend, c, &login.code_now()?).await?;
            sent_code = true;
        } else if let Some(u) = form.username.filter(|_| !sent_user && !login.username.is_empty()) {
            type_into(backend, u, &login.username).await?;
            sent_user = true;
        } else {
            break;
        }
        // Send the page: its button, or Enter in the field just filled.
        let send = match form.submit {
            Some(id) => Action::Click { id },
            None => Action::Press { key: "Enter".into() },
        };
        backend.perform(&send).await?;

        let Some(next) = backend.login_form().await? else { return Ok(Outcome::Done) };
        let next_host = secure_host(&next)?;
        if !b4ai_guard::host_matches(&next_host, &login.site) {
            return Ok(Outcome::OtherSite(next_host));
        }
        match (next.password.is_some(), next.code.is_some()) {
            // The password is asked again: it was not accepted.
            (true, false) if sent_password => return Ok(Outcome::StillAsks),
            // A password page after the username page, or a code page.
            (true, _) | (false, true) => form = next,
            // Only a username-like field is left.
            (false, false) => return Ok(if sent_password { Outcome::Done } else { Outcome::StillAsks }),
        }
    }
    Ok(if sent_password || sent_code { Outcome::Done } else { Outcome::StillAsks })
}

async fn type_into<B: Backend>(backend: &mut B, id: u32, text: &str) -> Result<()> {
    backend
        .perform(&Action::Type { id, text: text.to_string(), submit: false })
        .await
        .with_context(|| format!("filling sign-in field [{id}]"))
}

/// The host of the sign-in form, which must be served over https (or be
/// this computer): a saved password is never sent in the clear.
fn secure_host(form: &LoginForm) -> Result<String> {
    let host = host_of(&form.url).context("the sign-in form is not on a web page")?;
    let local = matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1") || host.ends_with(".localhost");
    if !form.url.starts_with("https://") && !local {
        bail!("not allowed: {host} doesn't use a secure connection (https), so the saved password won't be sent");
    }
    Ok(host)
}
