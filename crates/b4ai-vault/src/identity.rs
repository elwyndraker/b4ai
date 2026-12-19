//! The agent's signed identity (Web Bot Auth).
//!
//! The operator makes an Ed25519 key once (`b4ai identity init`) and names
//! the https origin that publishes its public half, the "signature agent".
//! b4AI then signs every request it sends (HTTP Message Signatures, RFC
//! 9421, as Cloudflare verifies them), so sites can check which agent is
//! visiting instead of guessing. The private key stays in the system
//! keychain (or a file only the user can read); the page and the AI never
//! see it.
//!
//! The operator hosts the key directory at
//! `<agent>/.well-known/http-message-signatures-directory` (see
//! [`Signer::directory`]) and registers that URL with Cloudflare.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD as B64, URL_SAFE_NO_PAD as B64URL};
use ed25519_dalek::{Signer as _, SigningKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::{create_private_dir, keychain_delete, keychain_get, keychain_set, now, write_private};

/// Where the key directory must be served, on the agent's origin.
pub const DIRECTORY_PATH: &str = "/.well-known/http-message-signatures-directory";
/// The key directory's content type.
pub const DIRECTORY_TYPE: &str = "application/http-message-signatures-directory+json";
/// How long one request signature stays valid. Short, so a copied
/// signature is soon useless ("a minute is often sufficient": Cloudflare).
const REQUEST_LIFETIME: u64 = 60;

/// Signs with the agent's key.
pub struct Signer {
    key: SigningKey,
    /// The JWK thumbprint of the public key (RFC 7638), base64url.
    keyid: String,
    /// The https origin that publishes the key directory.
    agent: String,
}

impl Signer {
    /// `agent` is the https origin that will publish the key directory,
    /// e.g. "https://bots.example.com".
    pub fn new(seed: &[u8; 32], agent: &str) -> Result<Self> {
        let key = SigningKey::from_bytes(seed);
        let keyid = thumbprint(&B64URL.encode(key.verifying_key().as_bytes()));
        Ok(Self { key, keyid, agent: agent_origin(agent)? })
    }

    pub fn keyid(&self) -> &str {
        &self.keyid
    }

    pub fn agent(&self) -> &str {
        &self.agent
    }

    /// The public key as a JWK (never the private part).
    pub fn jwk(&self) -> serde_json::Value {
        serde_json::json!({
            "kty": "OKP",
            "crv": "Ed25519",
            "x": B64URL.encode(self.key.verifying_key().as_bytes()),
        })
    }

    /// The three headers for a request to `url` at time `now`, or none if
    /// it is not an http(s) URL.
    pub fn headers_at(&self, url: &str, now: u64) -> Option<[(String, String); 3]> {
        let authority = authority(url)?;
        let agent = format!("\"{}\"", self.agent);
        let params = self.params("(\"@authority\" \"signature-agent\")", now, now + REQUEST_LIFETIME, "web-bot-auth");
        let base =
            format!("\"@authority\": {authority}\n\"signature-agent\": {agent}\n\"@signature-params\": {params}");
        let signature = B64.encode(self.key.sign(base.as_bytes()).to_bytes());
        Some([
            ("Signature-Agent".into(), agent),
            ("Signature-Input".into(), format!("sig1={params}")),
            ("Signature".into(), format!("sig1=:{signature}:")),
        ])
    }

    /// The key directory to publish at [`DIRECTORY_PATH`] on the agent's
    /// origin: the public key, and the signature the response must carry,
    /// valid from `now` until `expires`.
    pub fn directory(&self, now: u64, expires: u64) -> Directory {
        let authority = authority(&self.agent).unwrap_or_default();
        let params = self.params("(\"@authority\";req)", now, expires, "http-message-signatures-directory");
        let base = format!("\"@authority\";req: {authority}\n\"@signature-params\": {params}");
        let signature = B64.encode(self.key.sign(base.as_bytes()).to_bytes());
        let body = serde_json::to_string_pretty(&serde_json::json!({ "keys": [self.jwk()] })).unwrap_or_default();
        Directory { body, signature_input: format!("sig1={params}"), signature: format!("sig1=:{signature}:"), expires }
    }

    fn params(&self, components: &str, created: u64, expires: u64, tag: &str) -> String {
        let mut nonce = [0u8; 32];
        let _ = getrandom::fill(&mut nonce);
        format!(
            "{components};created={created};expires={expires};keyid=\"{}\";alg=\"ed25519\";nonce=\"{}\";tag=\"{tag}\"",
            self.keyid,
            B64.encode(nonce)
        )
    }
}

impl b4ai_core::RequestSigner for Signer {
    fn sign(&self, url: &str) -> Vec<(String, String)> {
        self.headers_at(url, now()).map(Vec::from).unwrap_or_default()
    }
}

/// The key directory and the headers its response must carry.
pub struct Directory {
    /// The JSON body (a JWK set).
    pub body: String,
    pub signature_input: String,
    pub signature: String,
    /// When the signature stops being valid (seconds since 1970).
    pub expires: u64,
}

impl Directory {
    /// A `_headers` file (Cloudflare Pages, Netlify) that serves the
    /// directory with its content type and signature.
    pub fn headers_file(&self) -> String {
        format!(
            "{DIRECTORY_PATH}\n  Content-Type: {DIRECTORY_TYPE}\n  Signature-Input: {}\n  Signature: {}\n",
            self.signature_input, self.signature
        )
    }
}

/// "https://Bots.Example.com/" → "https://bots.example.com". Only an https
/// origin: no path, query, user or quotes.
pub fn agent_origin(input: &str) -> Result<String> {
    let s = input.trim().trim_end_matches('/');
    let host = s
        .strip_prefix("https://")
        .ok_or_else(|| anyhow!("the agent must be an https:// address, e.g. https://bots.example.com"))?;
    if host.is_empty() || !host.contains('.') || host.chars().any(|c| !c.is_ascii_graphic() || "/?#@\"\\".contains(c)) {
        bail!("'{input}' is not an https origin (expected something like https://bots.example.com, with no path)");
    }
    Ok(format!("https://{}", host.to_ascii_lowercase()))
}

/// The `@authority` of an http(s) URL (RFC 9421): host and non-default
/// port, lowercased.
pub fn authority(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let default_port = match scheme.to_ascii_lowercase().as_str() {
        "https" => "443",
        "http" => "80",
        _ => return None,
    };
    let auth = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    let auth = auth.rsplit_once('@').map_or(auth, |(_, host)| host).to_ascii_lowercase();
    let host_end = auth.rfind(']').map_or(0, |i| i + 1);
    let auth = match auth[host_end..].rfind(':').map(|i| host_end + i) {
        Some(i) if auth[i + 1..].is_empty() || &auth[i + 1..] == default_port => auth[..i].to_string(),
        _ => auth,
    };
    (!auth.is_empty() && auth.is_ascii()).then_some(auth)
}

/// The RFC 7638 thumbprint of an Ed25519 public key (base64url `x`).
fn thumbprint(x: &str) -> String {
    B64URL.encode(Sha256::digest(format!(r#"{{"crv":"Ed25519","kty":"OKP","x":"{x}"}}"#).as_bytes()))
}

/// Where the private key is kept, as written in the file.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum KeyPlace {
    /// In the operating system's keychain, under this account name.
    Keychain { account: String },
    /// In `identity.key` next to the file, readable only by the user.
    File,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct IdentityFile {
    version: u32,
    agent: String,
    keyid: String,
    created: u64,
    key: KeyPlace,
}

/// How a new identity keeps its key.
pub enum NewKeyPlace {
    Keychain,
    /// A file only the user can read: for servers with no keychain.
    File,
}

/// The saved identity, in `<data dir>/identity`.
pub struct Identity {
    dir: PathBuf,
}

impl Identity {
    pub fn open() -> Result<Self> {
        let dir = b4ai_guard::data_dir().context("cannot find a data directory (set B4AI_DATA_DIR)")?.join("identity");
        Ok(Self::open_in(&dir))
    }

    pub fn open_in(dir: &Path) -> Self {
        Self { dir: dir.to_path_buf() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path(&self) -> PathBuf {
        self.dir.join("identity.json")
    }

    fn key_path(&self) -> PathBuf {
        self.dir.join("identity.key")
    }

    pub fn exists(&self) -> bool {
        self.path().is_file()
    }

    fn read(&self) -> Result<IdentityFile> {
        let bytes = std::fs::read(self.path()).context("no identity yet (make one with `b4ai identity init`)")?;
        let file: IdentityFile = serde_json::from_slice(&bytes).context("reading the identity file")?;
        if file.version != 1 {
            bail!("this identity was made by a newer b4AI (format {}); update b4ai", file.version);
        }
        Ok(file)
    }

    /// The key is in the operating system's keychain.
    pub fn uses_keychain(&self) -> Result<bool> {
        Ok(matches!(self.read()?.key, KeyPlace::Keychain { .. }))
    }

    fn account(&self) -> String {
        let dir = std::fs::canonicalize(&self.dir).unwrap_or_else(|_| self.dir.clone());
        format!("agent identity key ({})", dir.display())
    }

    /// Make a new key for `agent`. Never replaces an existing identity.
    pub fn create(&self, agent: &str, place: NewKeyPlace) -> Result<Signer> {
        if self.exists() {
            bail!("an identity already exists in {} (remove it with `b4ai identity forget`)", self.dir.display());
        }
        let agent = agent_origin(agent)?;
        create_private_dir(&self.dir)?;
        let mut seed = Zeroizing::new([0u8; 32]);
        getrandom::fill(seed.as_mut()).map_err(|e| anyhow!("no randomness: {e}"))?;
        let encoded = Zeroizing::new(B64.encode(seed.as_ref()));
        let key = match place {
            NewKeyPlace::Keychain => {
                let account = self.account();
                keychain_set(&account, &encoded)?;
                // Some keychains accept a value and then can't give it back.
                if keychain_get(&account)?.as_str() != encoded.as_str() {
                    bail!("the keychain did not keep the identity key");
                }
                KeyPlace::Keychain { account }
            }
            NewKeyPlace::File => {
                write_private(&self.key_path(), encoded.as_bytes())?;
                KeyPlace::File
            }
        };
        let signer = Signer::new(&seed, &agent)?;
        let file = IdentityFile { version: 1, agent, keyid: signer.keyid.clone(), created: now(), key };
        write_private(&self.path(), &serde_json::to_vec_pretty(&file)?)?;
        Ok(signer)
    }

    /// Load the key, ready to sign.
    pub fn load(&self) -> Result<Signer> {
        let file = self.read()?;
        let encoded = match &file.key {
            KeyPlace::Keychain { account } => keychain_get(account).context(
                "the identity key is not in the keychain any more; make a new one with \
                 `b4ai identity forget` and `b4ai identity init`",
            )?,
            KeyPlace::File => Zeroizing::new(
                std::fs::read_to_string(self.key_path())
                    .with_context(|| format!("reading {}", self.key_path().display()))?,
            ),
        };
        let bytes = Zeroizing::new(B64.decode(encoded.trim()).context("the identity key is damaged")?);
        let seed: Zeroizing<[u8; 32]> =
            Zeroizing::new(bytes.as_slice().try_into().map_err(|_| anyhow!("the identity key is damaged"))?);
        let signer = Signer::new(&seed, &file.agent)?;
        if signer.keyid != file.keyid {
            bail!("the identity key does not match {} (it was changed)", self.path().display());
        }
        Ok(signer)
    }

    /// Delete the identity and its key.
    pub fn destroy(&self) -> Result<()> {
        if let Ok(IdentityFile { key: KeyPlace::Keychain { account }, .. }) = self.read() {
            let _ = keychain_delete(&account);
        }
        for path in [self.key_path(), self.path()] {
            match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signature, Verifier};

    /// test-key-ed25519 from RFC 9421, appendix B.1.4 (PKCS#8; the seed is
    /// the last 32 bytes). Cloudflare's documentation uses it too.
    fn rfc_key() -> [u8; 32] {
        let der = B64.decode("MC4CAQAwBQYDK2VwBCIEIJ+DYvh6SEqVTm50DFtMDoQikTmiCqirVv9mWG9qfSnF").unwrap();
        der[der.len() - 32..].try_into().unwrap()
    }

    /// Pull `name=value` out of a Signature-Input parameter list.
    fn param<'a>(input: &'a str, name: &str) -> &'a str {
        let at = input.find(&format!(";{name}=")).unwrap() + name.len() + 2;
        let rest = &input[at..];
        rest[..rest.find(';').unwrap_or(rest.len())].trim_matches('"')
    }

    #[test]
    fn key_id_matches_the_published_examples() {
        let s = Signer::new(&rfc_key(), "https://signature-agent.test").unwrap();
        assert_eq!(s.jwk()["x"], "JrQLj5P_89iXES9-vFgrIy29clF9CC_oPPsw3c5D0bs");
        assert_eq!(s.keyid(), "poqkLGiymh_W0uP6PZFw-dvez3QJT5SolqXBCW38r0U");
    }

    #[test]
    fn request_signatures_verify() {
        let s = Signer::new(&rfc_key(), "https://Signature-Agent.test/").unwrap();
        let [(n1, agent), (n2, input), (n3, sig)] =
            s.headers_at("https://User@Example.COM:443/path?q=1#x", 1_735_689_600).unwrap();
        assert_eq!((n1.as_str(), n2.as_str(), n3.as_str()), ("Signature-Agent", "Signature-Input", "Signature"));
        assert_eq!(agent, "\"https://signature-agent.test\"", "a quoted string, never the dictionary form");
        let params = input.strip_prefix("sig1=").unwrap();
        assert!(params.starts_with("(\"@authority\" \"signature-agent\");created=1735689600;expires=1735689660;"));
        assert_eq!(param(params, "keyid"), s.keyid());
        assert_eq!(param(params, "alg"), "ed25519");
        assert_eq!(param(params, "tag"), "web-bot-auth");
        assert_eq!(B64.decode(param(params, "nonce")).unwrap().len(), 32);

        let base =
            format!("\"@authority\": example.com\n\"signature-agent\": {agent}\n\"@signature-params\": {params}");
        let raw = B64.decode(sig.strip_prefix("sig1=:").unwrap().strip_suffix(':').unwrap()).unwrap();
        let sig = Signature::from_bytes(&raw.try_into().unwrap());
        s.key.verifying_key().verify(base.as_bytes(), &sig).unwrap();

        let [_, (_, input2), _] = s.headers_at("https://example.com/", 1_735_689_600).unwrap();
        assert_ne!(param(&input2, "nonce"), param(params, "nonce"), "a fresh nonce every time");
        assert!(s.headers_at("data:text/html,hi", 0).is_none() && s.headers_at("chrome://version", 0).is_none());
    }

    #[test]
    fn directory_is_signed_for_its_own_host() {
        let s = Signer::new(&rfc_key(), "https://bots.example.com").unwrap();
        let d = s.directory(1_750_000_000, 1_750_600_000);
        let body: serde_json::Value = serde_json::from_str(&d.body).unwrap();
        assert_eq!(body["keys"][0], s.jwk());
        assert!(body["keys"][0].get("d").is_none(), "never the private key");
        let params = d.signature_input.strip_prefix("sig1=").unwrap();
        assert!(params.starts_with("(\"@authority\";req);created=1750000000;expires=1750600000;"));
        assert_eq!(param(params, "tag"), "http-message-signatures-directory");
        let base = format!("\"@authority\";req: bots.example.com\n\"@signature-params\": {params}");
        let raw = B64.decode(d.signature.strip_prefix("sig1=:").unwrap().strip_suffix(':').unwrap()).unwrap();
        s.key.verifying_key().verify(base.as_bytes(), &Signature::from_bytes(&raw.try_into().unwrap())).unwrap();
        let h = d.headers_file();
        assert!(h.starts_with("/.well-known/http-message-signatures-directory\n"));
        assert!(h.contains("Content-Type: application/http-message-signatures-directory+json"));
    }

    #[test]
    fn authority_and_origin_rules() {
        assert_eq!(authority("http://Example.com:80/").unwrap(), "example.com");
        assert_eq!(authority("https://example.com:8443/x").unwrap(), "example.com:8443");
        assert_eq!(authority("http://127.0.0.1:3000").unwrap(), "127.0.0.1:3000");
        assert_eq!(authority("https://[::1]:443/").unwrap(), "[::1]");
        assert_eq!(authority("https://[::1]:8443/").unwrap(), "[::1]:8443");
        assert!(authority("ftp://example.com").is_none() && authority("about:blank").is_none());
        assert_eq!(agent_origin(" https://Bots.Example.com/ ").unwrap(), "https://bots.example.com");
        for bad in ["http://bots.example.com", "https://bots.example.com/path", "https://", "bots.example.com"] {
            assert!(agent_origin(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn saved_in_a_file_and_reloaded() {
        let dir = tempfile::tempdir().unwrap();
        let id = Identity::open_in(dir.path());
        assert!(!id.exists() && id.load().is_err());
        let made = id.create("https://bots.example.com", NewKeyPlace::File).unwrap();
        assert!(id.create("https://bots.example.com", NewKeyPlace::File).is_err(), "never replaces a key");
        assert!(!id.uses_keychain().unwrap());
        let loaded = id.load().unwrap();
        assert_eq!((loaded.keyid(), loaded.agent()), (made.keyid(), "https://bots.example.com"));
        let text = std::fs::read_to_string(dir.path().join("identity.json")).unwrap();
        assert!(!text.contains(&B64.encode(made.key.to_bytes())), "the key is not in the description file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join("identity.key")).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "only the user can read the key");
        }
        id.destroy().unwrap();
        assert!(!id.exists() && !dir.path().join("identity.key").exists());
    }
}
