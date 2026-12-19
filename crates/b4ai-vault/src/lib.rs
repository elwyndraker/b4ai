//! Saved logins for the agent.
//!
//! The person saves a site's username and password once (`b4ai logins add`).
//! They are kept in one file, encrypted with XChaCha20-Poly1305. The key is
//! held by the operating system's keychain (macOS Keychain, Windows
//! Credential Manager, the Secret Service on Linux) or, where there is none,
//! derived from a passphrase with Argon2id. When the agent asks to log in,
//! b4AI types the password into the site itself ([`log_in`]); the AI only
//! learns whether it worked.

pub mod identity;
mod login;
pub mod totp;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

pub use login::log_in;

/// Argon2id settings for a passphrase: 64 MiB, 3 passes (as for wallets).
const KDF_MEMORY_KIB: u32 = 64 * 1024;
const KDF_PASSES: u32 = 3;
/// Bound into every encryption, so a file from something else can't pass.
const AAD: &[u8] = b"b4ai-vault-1";
const KEYCHAIN_SERVICE: &str = "b4ai";

/// One saved login. The password and the two-step key never leave this
/// program except into the site's own sign-in fields.
#[derive(Clone, Serialize, Deserialize)]
pub struct Login {
    /// The site, as a host name: "github.com" also covers its subdomains.
    pub site: String,
    pub username: String,
    password: String,
    /// Base32 key for one-time codes (two-step verification), if saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    totp: Option<String>,
    /// When it was saved (seconds since 1970).
    pub added: u64,
}

impl Login {
    /// `site` may be a host ("github.com") or a URL; `totp` a base32 key or
    /// an otpauth:// link.
    pub fn new(site: &str, username: &str, password: &str, totp: Option<&str>) -> Result<Self> {
        let site = site_of(site)?;
        if password.is_empty() {
            bail!("the password is empty");
        }
        let totp = totp.map(totp::parse_secret).transpose()?;
        Ok(Self { site, username: username.trim().to_string(), password: password.to_string(), totp, added: now() })
    }

    /// A one-time code key is saved with this login.
    pub fn has_code(&self) -> bool {
        self.totp.is_some()
    }

    pub(crate) fn password(&self) -> &str {
        &self.password
    }

    /// The current one-time code.
    pub(crate) fn code_now(&self) -> Result<Zeroizing<String>> {
        let key = self.totp.as_deref().context("no two-step key is saved for this login")?;
        Ok(Zeroizing::new(totp::code(key, now())?))
    }
}

impl Drop for Login {
    fn drop(&mut self) {
        self.password.zeroize();
        if let Some(t) = &mut self.totp {
            t.zeroize();
        }
    }
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Login")
            .field("site", &self.site)
            .field("username", &self.username)
            .field("password", &"•••")
            .field("totp", &self.totp.as_ref().map(|_| "•••"))
            .finish()
    }
}

/// The host a login is saved under: "https://www.GitHub.com/login" →
/// "github.com" (a leading "www." is dropped, so the login works on the
/// bare domain and all its subdomains).
pub fn site_of(input: &str) -> Result<String> {
    let s = input.trim();
    let url = if s.contains("://") { s.to_string() } else { format!("https://{s}") };
    let host = b4ai_guard::host_of(&url).with_context(|| format!("'{input}' is not a site name"))?;
    if !host.contains('.') && host != "localhost" {
        bail!("'{input}' is not a site name (expected something like github.com)");
    }
    Ok(host.strip_prefix("www.").filter(|h| h.contains('.')).unwrap_or(&host).to_string())
}

/// Where the vault's key is kept, as written in the file.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum KeyInfo {
    /// In the operating system's keychain, under this account name.
    Keychain { account: String },
    /// Derived from a passphrase with Argon2id.
    Passphrase { salt: String, memory_kib: u32, passes: u32 },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct VaultFile {
    version: u32,
    key: KeyInfo,
    nonce: String,
    ciphertext: String,
}

/// How a new vault keeps its key.
pub enum NewKey {
    /// In the operating system's keychain.
    Keychain,
    Passphrase(Zeroizing<String>),
}

/// The vault on disk (locked).
pub struct Vault {
    dir: PathBuf,
}

impl Vault {
    /// The vault in `<data dir>/vault`.
    pub fn open() -> Result<Self> {
        let dir = b4ai_guard::data_dir().context("cannot find a data directory (set B4AI_DATA_DIR)")?.join("vault");
        Ok(Self::open_in(&dir))
    }

    pub fn open_in(dir: &Path) -> Self {
        Self { dir: dir.to_path_buf() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path(&self) -> PathBuf {
        self.dir.join("vault.json")
    }

    pub fn exists(&self) -> bool {
        self.path().is_file()
    }

    fn read(&self) -> Result<VaultFile> {
        let bytes =
            std::fs::read(self.path()).context("no saved logins yet (add one with `b4ai logins add <site>`)")?;
        serde_json::from_slice(&bytes).context("reading the vault file")
    }

    /// The key is in the operating system's keychain (no passphrase needed).
    pub fn uses_keychain(&self) -> Result<bool> {
        Ok(matches!(self.read()?.key, KeyInfo::Keychain { .. }))
    }

    /// The keychain account name for this vault (one per data directory).
    fn account(&self) -> String {
        let dir = std::fs::canonicalize(&self.dir).unwrap_or_else(|_| self.dir.clone());
        format!("vault key ({})", dir.display())
    }

    /// Make a new, empty vault.
    pub fn create(&self, key: NewKey) -> Result<Unlocked> {
        if self.exists() {
            bail!("a vault already exists in {}", self.dir.display());
        }
        create_private_dir(&self.dir)?;
        let (info, key) = match key {
            NewKey::Keychain => {
                let mut raw = Zeroizing::new([0u8; 32]);
                getrandom::fill(raw.as_mut()).map_err(|e| anyhow!("no randomness: {e}"))?;
                let account = self.account();
                keychain_set(&account, &B64.encode(raw.as_ref()))?;
                // Some keychains accept a value and then can't give it back:
                // check before relying on it.
                let back = keychain_get(&account)?;
                if back.as_str() != B64.encode(raw.as_ref()) {
                    bail!("the keychain did not keep the vault key");
                }
                (KeyInfo::Keychain { account }, raw)
            }
            NewKey::Passphrase(pass) => {
                if pass.chars().count() < 8 {
                    bail!("the passphrase must be at least 8 characters");
                }
                let mut salt = [0u8; 16];
                getrandom::fill(&mut salt).map_err(|e| anyhow!("no randomness: {e}"))?;
                let key = derive(&pass, &salt, KDF_MEMORY_KIB, KDF_PASSES)?;
                (KeyInfo::Passphrase { salt: B64.encode(salt), memory_kib: KDF_MEMORY_KIB, passes: KDF_PASSES }, key)
            }
        };
        let vault = Unlocked { path: self.path(), info, key, logins: vec![] };
        vault.save()?;
        Ok(vault)
    }

    /// Open the vault. `passphrase` is only called when the key isn't in
    /// the keychain.
    pub fn unlock(&self, passphrase: impl FnOnce() -> Result<Zeroizing<String>>) -> Result<Unlocked> {
        let file = self.read()?;
        if file.version != 1 {
            bail!("this vault was made by a newer b4AI (format {}); update b4ai", file.version);
        }
        let key = match &file.key {
            KeyInfo::Keychain { account } => {
                let encoded = keychain_get(account).context(
                    "the vault key is not in the keychain any more; the saved logins can't be read. \
                     Remove the vault folder and add the logins again",
                )?;
                let bytes = Zeroizing::new(B64.decode(encoded.as_bytes()).context("the vault key is damaged")?);
                let key: [u8; 32] = bytes.as_slice().try_into().map_err(|_| anyhow!("the vault key is damaged"))?;
                Zeroizing::new(key)
            }
            KeyInfo::Passphrase { salt, memory_kib, passes } => {
                let pass = passphrase()?;
                derive(&pass, &B64.decode(salt).context("bad salt")?, *memory_kib, *passes)?
            }
        };
        let cipher = XChaCha20Poly1305::new_from_slice(key.as_ref()).map_err(|_| anyhow!("bad key"))?;
        let nonce: [u8; 24] =
            B64.decode(&file.nonce)?.try_into().map_err(|_| anyhow!("the vault file is damaged (nonce)"))?;
        let sealed = B64.decode(&file.ciphertext).context("the vault file is damaged")?;
        let plain = Zeroizing::new(
            cipher
                .decrypt(&XNonce::from(nonce), Payload { msg: &sealed, aad: AAD })
                .map_err(|_| anyhow!("wrong passphrase for the saved logins (or the vault file was changed)"))?,
        );
        let logins: Vec<Login> = serde_json::from_slice(&plain).context("reading the saved logins")?;
        Ok(Unlocked { path: self.path(), info: file.key, key, logins })
    }

    /// Delete the vault and its key in the keychain. The saved logins are gone.
    pub fn destroy(&self) -> Result<()> {
        if let Ok(VaultFile { key: KeyInfo::Keychain { account }, .. }) = self.read() {
            let _ = keychain_delete(&account);
        }
        match std::fs::remove_file(self.path()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
}

/// The vault, open. Passwords are wiped from memory when it is dropped.
pub struct Unlocked {
    path: PathBuf,
    info: KeyInfo,
    key: Zeroizing<[u8; 32]>,
    logins: Vec<Login>,
}

impl Unlocked {
    pub fn logins(&self) -> &[Login] {
        &self.logins
    }

    /// The login to use on `host`: saved for that site or a parent domain
    /// ("github.com" is used on "gist.github.com"). The most specific wins.
    pub fn find(&self, host: &str) -> Option<&Login> {
        self.logins.iter().filter(|l| b4ai_guard::host_matches(host, &l.site)).max_by_key(|l| l.site.len())
    }

    /// Add a login, replacing one saved for the same site. Returns true if
    /// one was replaced. Call [`save`](Self::save) afterwards.
    pub fn add(&mut self, login: Login) -> bool {
        let before = self.logins.len();
        self.logins.retain(|l| l.site != login.site);
        let replaced = self.logins.len() < before;
        self.logins.push(login);
        self.logins.sort_by(|a, b| a.site.cmp(&b.site));
        replaced
    }

    /// Remove the login saved for `site`. Returns false if there was none.
    pub fn remove(&mut self, site: &str) -> Result<bool> {
        let site = site_of(site)?;
        let before = self.logins.len();
        self.logins.retain(|l| l.site != site);
        Ok(self.logins.len() < before)
    }

    /// Encrypt and write the vault (a fresh nonce every time).
    pub fn save(&self) -> Result<()> {
        let mut nonce = [0u8; 24];
        getrandom::fill(&mut nonce).map_err(|e| anyhow!("no randomness: {e}"))?;
        let cipher = XChaCha20Poly1305::new_from_slice(self.key.as_ref()).map_err(|_| anyhow!("bad key"))?;
        let plain = Zeroizing::new(serde_json::to_vec(&self.logins)?);
        let sealed = cipher
            .encrypt(&XNonce::from(nonce), Payload { msg: &plain, aad: AAD })
            .map_err(|_| anyhow!("encryption failed"))?;
        let file =
            VaultFile { version: 1, key: self.info.clone(), nonce: B64.encode(nonce), ciphertext: B64.encode(sealed) };
        write_private(&self.path, &serde_json::to_vec_pretty(&file)?)
    }
}

/// The passphrase: `$B4AI_VAULT_PASSPHRASE`, else asked on the terminal.
pub fn passphrase() -> Result<Zeroizing<String>> {
    if let Ok(p) = std::env::var("B4AI_VAULT_PASSPHRASE") {
        return Ok(Zeroizing::new(p));
    }
    rpassword::prompt_password("Passphrase for saved logins: ").map(Zeroizing::new).map_err(|_| {
        anyhow!(
            "the saved logins are locked with a passphrase and there is no terminal to ask for it: \
             set B4AI_VAULT_PASSPHRASE in this app's settings for b4ai"
        )
    })
}

/// The passphrase from `$B4AI_VAULT_PASSPHRASE` only. For AI apps, where
/// nobody can type at a terminal (and a prompt would disturb the app).
pub fn passphrase_from_env() -> Result<Zeroizing<String>> {
    std::env::var("B4AI_VAULT_PASSPHRASE").map(Zeroizing::new).map_err(|_| {
        anyhow!(
            "the saved logins are locked with a passphrase: the user can set B4AI_VAULT_PASSPHRASE \
             in this app's settings for b4ai"
        )
    })
}

/// A passphrase for a new vault: `$B4AI_VAULT_PASSPHRASE`, or typed twice.
pub fn new_passphrase() -> Result<Zeroizing<String>> {
    if let Ok(p) = std::env::var("B4AI_VAULT_PASSPHRASE") {
        return Ok(Zeroizing::new(p));
    }
    let a = Zeroizing::new(rpassword::prompt_password("New passphrase for saved logins (8+ characters): ")?);
    let b = Zeroizing::new(rpassword::prompt_password("Same passphrase again: ")?);
    if a != b {
        bail!("the two passphrases are different");
    }
    Ok(a)
}

fn derive(passphrase: &str, salt: &[u8], memory_kib: u32, passes: u32) -> Result<Zeroizing<[u8; 32]>> {
    let params = Params::new(memory_kib, passes, 1, Some(32)).map_err(|e| anyhow!("bad key settings: {e}"))?;
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passphrase.as_bytes(), salt, key.as_mut())
        .map_err(|e| anyhow!("key derivation failed: {e}"))?;
    Ok(key)
}

// The keychain is reached on a thread of its own: its Linux backend runs
// its own event loop, which must not run inside the program's async runtime.
fn keychain<T: Send + 'static>(f: impl FnOnce() -> keyring::Result<T> + Send + 'static) -> Result<T> {
    std::thread::spawn(f)
        .join()
        .map_err(|_| anyhow!("the keychain stopped unexpectedly"))?
        .map_err(|e| anyhow!("keychain: {e}"))
}

fn keychain_set(account: &str, value: &str) -> Result<()> {
    let (account, value) = (account.to_string(), Zeroizing::new(value.to_string()));
    keychain(move || keyring::Entry::new(KEYCHAIN_SERVICE, &account)?.set_password(&value))
}

fn keychain_get(account: &str) -> Result<Zeroizing<String>> {
    let account = account.to_string();
    keychain(move || keyring::Entry::new(KEYCHAIN_SERVICE, &account)?.get_password()).map(Zeroizing::new)
}

fn keychain_delete(account: &str) -> Result<()> {
    let account = account.to_string();
    keychain(move || keyring::Entry::new(KEYCHAIN_SERVICE, &account)?.delete_credential())
}

fn create_private_dir(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

/// Write a file only the user can read, replacing the old one in one step.
fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&tmp).with_context(|| format!("writing {}", tmp.display()))?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pass(p: &str) -> Zeroizing<String> {
        Zeroizing::new(p.to_string())
    }

    #[test]
    fn saves_and_reopens_with_a_passphrase() {
        let dir = tempfile::tempdir().unwrap();
        let v = Vault::open_in(dir.path());
        assert!(!v.exists());
        let mut u = v.create(NewKey::Passphrase(pass("correct horse"))).unwrap();
        assert!(!u.add(Login::new("https://GitHub.com/login", "octo", "hunter22", None).unwrap()));
        assert!(u.add(Login::new("github.com", "octo2", "hunter23", None).unwrap()), "same site replaces");
        u.add(Login::new("gist.github.com", "gisty", "pw", None).unwrap());
        u.save().unwrap();
        drop(u);

        let text = std::fs::read_to_string(dir.path().join("vault.json")).unwrap();
        assert!(!text.contains("hunter23") && !text.contains("octo2"), "nothing readable on disk");
        assert!(!v.uses_keychain().unwrap());

        let err = v.unlock(|| Ok(pass("wrong horse"))).err().unwrap().to_string();
        assert!(err.contains("wrong passphrase"), "{err}");
        let u = v.unlock(|| Ok(pass("correct horse"))).unwrap();
        assert_eq!(u.logins().len(), 2);
        assert_eq!(u.find("github.com").unwrap().username, "octo2");
        assert_eq!(u.find("www.github.com").unwrap().username, "octo2", "subdomains use the parent's login");
        assert_eq!(u.find("gist.github.com").unwrap().username, "gisty", "the most specific site wins");
        assert!(u.find("notgithub.com").is_none() && u.find("github.com.evil.example").is_none());
        assert_eq!(u.find("github.com").unwrap().password(), "hunter23");
        assert!(format!("{:?}", u.logins()).contains("•••") && !format!("{:?}", u.logins()).contains("hunter"));
    }

    #[test]
    fn a_changed_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let v = Vault::open_in(dir.path());
        let mut u = v.create(NewKey::Passphrase(pass("correct horse"))).unwrap();
        u.add(Login::new("example.com", "a", "b", None).unwrap());
        u.save().unwrap();
        let path = dir.path().join("vault.json");
        let mut file: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let mut ct = B64.decode(file["ciphertext"].as_str().unwrap()).unwrap();
        ct[0] ^= 1;
        file["ciphertext"] = B64.encode(ct).into();
        std::fs::write(&path, file.to_string()).unwrap();
        assert!(v.unlock(|| Ok(pass("correct horse"))).is_err());
    }

    #[test]
    fn checks_its_input() {
        assert_eq!(site_of("https://Accounts.Example.com:8443/x?y").unwrap(), "accounts.example.com");
        assert_eq!(site_of("localhost").unwrap(), "localhost");
        assert_eq!(site_of("https://www.GitHub.com/login").unwrap(), "github.com");
        assert!(site_of("not a site").is_err() && site_of("intranet").is_err());
        assert!(Login::new("example.com", "a", "", None).is_err());
        assert!(Login::new("example.com", "a", "b", Some("not base32!")).is_err());
        let dir = tempfile::tempdir().unwrap();
        assert!(Vault::open_in(dir.path()).create(NewKey::Passphrase(pass("short"))).is_err());
        let v = Vault::open_in(dir.path());
        v.create(NewKey::Passphrase(pass("long enough"))).unwrap();
        assert!(v.create(NewKey::Passphrase(pass("long enough"))).is_err(), "never overwrites a vault");
        v.destroy().unwrap();
        assert!(!v.exists());
    }
}
