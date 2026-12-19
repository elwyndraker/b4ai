//! `b4ai identity ...`: the agent's signed identity (Web Bot Auth), so
//! sites can check which agent is visiting.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use b4ai_vault::identity::{DIRECTORY_PATH, Identity, NewKeyPlace, Signer};
use clap::Subcommand;

/// Cloudflare's test address: 200 when the signature verifies, 401 when it
/// is well formed but the key isn't registered (yet), 400 otherwise.
const CHECK_URL: &str = "https://crawltest.com/cdn-cgi/web-bot-auth";

#[derive(Subcommand)]
pub enum IdentityAction {
    /// Make the agent's signing key. From then on b4AI signs every request
    /// with it (turn that off for one run with --no-identity).
    Init {
        /// The https address that will publish the public key, e.g.
        /// https://bots.example.com (a domain you control).
        agent: String,
        /// Keep the key in a file only you can read, instead of the system
        /// keychain (for servers with no keychain).
        #[arg(long)]
        key_file: bool,
    },
    /// Show the identity: its address, key id and public key.
    Show,
    /// Write the key directory to publish on the agent's address, with a
    /// `_headers` file for Cloudflare Pages or Netlify.
    Directory {
        /// Folder to write into.
        #[arg(long, default_value = "b4ai-identity")]
        out: PathBuf,
        /// How many days the directory's signature stays valid. Publish
        /// again before then.
        #[arg(long, default_value_t = 30)]
        days: u64,
    },
    /// Send one signed request to Cloudflare's test address and say what it
    /// thinks of the signature.
    Check,
    /// Delete the identity and its key.
    Forget {
        /// Confirm.
        #[arg(long)]
        yes: bool,
    },
}

pub async fn run(action: IdentityAction) -> Result<()> {
    let id = Identity::open()?;
    match action {
        IdentityAction::Init { agent, key_file } => {
            let signer = if key_file {
                id.create(&agent, NewKeyPlace::File)?
            } else {
                match id.create(&agent, NewKeyPlace::Keychain) {
                    Ok(s) => s,
                    Err(e) if !id.exists() => {
                        eprintln!("the system keychain isn't available ({e:#}); keeping the key in a private file");
                        id.create(&agent, NewKeyPlace::File)?
                    }
                    Err(e) => return Err(e),
                }
            };
            say!("made the identity for {} (key id {})", signer.agent(), signer.keyid());
            say!("{}", where_key(&id));
            say!("b4AI now signs every request with it. Next:");
            say!("  1. b4ai identity directory   (writes the files to publish)");
            say!("  2. publish them so {}{DIRECTORY_PATH} serves the key", signer.agent());
            say!("  3. register that URL in Cloudflare: BotBase > Submission form > Web Bot Auth");
            say!("  4. b4ai identity check       (says whether Cloudflare recognises the signature)");
        }
        IdentityAction::Show => {
            let signer = id.load()?;
            say!("agent:   {}", signer.agent());
            say!("key id:  {}", signer.keyid());
            say!("key directory: {}{DIRECTORY_PATH}", signer.agent());
            say!("public key: {}", signer.jwk());
            say!("{}", where_key(&id));
        }
        IdentityAction::Directory { out, days } => {
            if days == 0 {
                bail!("--days must be at least 1");
            }
            let signer = id.load()?;
            let now = now();
            let dir = signer.directory(now, now + days * 86_400);
            let file = out.join(DIRECTORY_PATH.trim_start_matches('/'));
            std::fs::create_dir_all(file.parent().context("bad path")?)?;
            std::fs::write(&file, &dir.body).with_context(|| format!("writing {}", file.display()))?;
            let headers = out.join("_headers");
            std::fs::write(&headers, dir.headers_file()).with_context(|| format!("writing {}", headers.display()))?;
            say!("wrote {} and {}", file.display(), headers.display());
            say!("publish the folder at {} (Cloudflare Pages and Netlify read _headers).", signer.agent());
            say!("Elsewhere, serve {DIRECTORY_PATH} with these headers:");
            say!("  Content-Type: {}", b4ai_vault::identity::DIRECTORY_TYPE);
            say!("  Signature-Input: {}", dir.signature_input);
            say!("  Signature: {}", dir.signature);
            say!("The signature is valid for {days} days: run this again and republish before then.");
        }
        IdentityAction::Check => check(&id.load()?).await?,
        IdentityAction::Forget { yes } => {
            if !yes {
                bail!(
                    "this deletes the agent's signing key; sites that know it won't recognise the agent. Run again with --yes"
                );
            }
            id.destroy()?;
            say!("deleted the identity and its key");
        }
    }
    Ok(())
}

async fn check(signer: &Signer) -> Result<()> {
    let mut req = reqwest::Client::new().get(CHECK_URL);
    for (name, value) in signer.headers_at(CHECK_URL, now()).context("cannot sign the test address")? {
        req = req.header(name, value);
    }
    let status = req.send().await.context("could not reach Cloudflare's test address")?.status().as_u16();
    match status {
        200 => say!("verified: Cloudflare recognises {} (key id {})", signer.agent(), signer.keyid()),
        401 => say!(
            "well formed, but Cloudflare doesn't know this key yet. Publish the directory and register \
             {}{DIRECTORY_PATH}; keys take up to a day to work after approval",
            signer.agent()
        ),
        400 => bail!("Cloudflare could not read the signature (400). Please report this as a b4AI bug"),
        other => bail!("unexpected answer from Cloudflare's test address: {other}"),
    }
    Ok(())
}

fn where_key(id: &Identity) -> String {
    match id.uses_keychain() {
        Ok(true) => "the private key is in the system keychain".to_string(),
        _ => format!("the private key is in {} (only you can read it)", id.dir().join("identity.key").display()),
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}
