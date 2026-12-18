//! Wallet keys, encrypted on disk with a passphrase.
//!
//! Each wallet is a JSON file holding its public address and its 32-byte
//! secret (EVM private key or Solana seed) encrypted with XChaCha20-Poly1305
//! under a key derived from the passphrase with Argon2id. The agent never
//! sees secrets; they are only decrypted in this process, when needed.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use chacha20poly1305::aead::Aead;
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::networks::Family;

/// Argon2id settings: 64 MiB, 3 passes. Stored per file so they can change.
const KDF_MEMORY_KIB: u32 = 64 * 1024;
const KDF_PASSES: u32 = 3;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WalletFile {
    pub name: String,
    pub family: Family,
    /// 0x… (EVM) or base58 (Solana).
    pub address: String,
    pub created: u64,
    kdf: Kdf,
    nonce: String,
    ciphertext: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Kdf {
    algorithm: String,
    salt: String,
    memory_kib: u32,
    passes: u32,
}

/// Which wallet the agent uses for each family.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Selected {
    pub evm: Option<String>,
    pub solana: Option<String>,
}

pub struct Keystore {
    dir: PathBuf,
}

impl Keystore {
    pub fn open() -> Result<Self> {
        let dir = b4ai_guard::data_dir().context("cannot find a data directory (set B4AI_DATA_DIR)")?.join("wallets");
        Self::open_in(&dir)
    }

    pub fn open_in(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        }
        Ok(Self { dir: dir.to_path_buf() })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.wallet.json"))
    }

    /// Make a new wallet with a fresh random key.
    pub fn create(&self, name: &str, family: Family, passphrase: &str) -> Result<WalletFile> {
        let mut secret = Zeroizing::new([0u8; 32]);
        getrandom::fill(secret.as_mut()).map_err(|e| anyhow!("no randomness: {e}"))?;
        if family == Family::Evm {
            // Not every 32-byte value is a valid secp256k1 key (astronomically
            // unlikely to fail, but check anyway).
            crate::evm::address_of(&secret)?;
        }
        self.store(name, family, &secret, passphrase)
    }

    /// Import an existing key: an EVM private key in hex, or a Solana key as
    /// base58 (64-byte keypair or 32-byte seed) or a solana-keygen JSON array.
    pub fn import(&self, name: &str, family: Family, key: &str, passphrase: &str) -> Result<WalletFile> {
        let secret = parse_secret(family, key)?;
        self.store(name, family, &secret, passphrase)
    }

    fn store(&self, name: &str, family: Family, secret: &[u8; 32], passphrase: &str) -> Result<WalletFile> {
        check_name(name)?;
        let path = self.path(name);
        if path.exists() {
            bail!("a wallet named '{name}' already exists");
        }
        let address = match family {
            Family::Evm => crate::evm::address_of(secret)?,
            Family::Solana => crate::solana::address_of(secret),
        };
        let mut salt = [0u8; 16];
        let mut nonce = [0u8; 24];
        getrandom::fill(&mut salt).map_err(|e| anyhow!("no randomness: {e}"))?;
        getrandom::fill(&mut nonce).map_err(|e| anyhow!("no randomness: {e}"))?;
        let key = derive(passphrase, &salt, KDF_MEMORY_KIB, KDF_PASSES)?;
        let cipher = XChaCha20Poly1305::new_from_slice(key.as_ref()).map_err(|_| anyhow!("bad key"))?;
        // The address is bound in as associated data, so a file can't be
        // edited to show a different address for the same key.
        let sealed = cipher
            .encrypt(&XNonce::from(nonce), chacha20poly1305::aead::Payload { msg: secret, aad: address.as_bytes() })
            .map_err(|_| anyhow!("encryption failed"))?;
        let file = WalletFile {
            name: name.into(),
            family,
            address,
            created: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
            kdf: Kdf {
                algorithm: "argon2id".into(),
                salt: B64.encode(salt),
                memory_kib: KDF_MEMORY_KIB,
                passes: KDF_PASSES,
            },
            nonce: B64.encode(nonce),
            ciphertext: B64.encode(sealed),
        };
        write_private(&path, &serde_json::to_vec_pretty(&file)?)?;
        // The first wallet of a family becomes the agent's wallet.
        let mut sel = self.selected();
        let slot = match family {
            Family::Evm => &mut sel.evm,
            Family::Solana => &mut sel.solana,
        };
        if slot.is_none() {
            *slot = Some(name.into());
            self.save_selected(&sel)?;
        }
        Ok(file)
    }

    pub fn list(&self) -> Result<Vec<WalletFile>> {
        let mut out = vec![];
        for e in std::fs::read_dir(&self.dir)?.flatten() {
            let p = e.path();
            if p.to_string_lossy().ends_with(".wallet.json") {
                out.push(
                    serde_json::from_slice(&std::fs::read(&p)?).with_context(|| format!("reading {}", p.display()))?,
                );
            }
        }
        out.sort_by(|a: &WalletFile, b| a.name.cmp(&b.name));
        Ok(out)
    }

    pub fn load(&self, name: &str) -> Result<WalletFile> {
        check_name(name)?;
        let p = self.path(name);
        let bytes = std::fs::read(&p).with_context(|| format!("no wallet named '{name}'"))?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub fn remove(&self, name: &str) -> Result<()> {
        check_name(name)?;
        std::fs::remove_file(self.path(name)).with_context(|| format!("no wallet named '{name}'"))?;
        let mut sel = self.selected();
        if sel.evm.as_deref() == Some(name) {
            sel.evm = None;
        }
        if sel.solana.as_deref() == Some(name) {
            sel.solana = None;
        }
        self.save_selected(&sel)
    }

    pub fn selected(&self) -> Selected {
        std::fs::read(self.dir.join("selected.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// Make `name` the agent's wallet for its family.
    pub fn select(&self, name: &str) -> Result<WalletFile> {
        let w = self.load(name)?;
        let mut sel = self.selected();
        match w.family {
            Family::Evm => sel.evm = Some(name.into()),
            Family::Solana => sel.solana = Some(name.into()),
        }
        self.save_selected(&sel)?;
        Ok(w)
    }

    fn save_selected(&self, sel: &Selected) -> Result<()> {
        write_private(&self.dir.join("selected.json"), &serde_json::to_vec_pretty(sel)?)
    }

    pub fn agent_wallet(&self, family: Family) -> Option<WalletFile> {
        let sel = self.selected();
        let name = match family {
            Family::Evm => sel.evm,
            Family::Solana => sel.solana,
        }?;
        self.load(&name).ok()
    }
}

impl WalletFile {
    /// Decrypt the secret. Fails on a wrong passphrase or a changed file.
    pub fn unlock(&self, passphrase: &str) -> Result<Zeroizing<[u8; 32]>> {
        anyhow::ensure!(self.kdf.algorithm == "argon2id", "unsupported key format");
        let salt = B64.decode(&self.kdf.salt)?;
        let nonce: [u8; 24] = B64.decode(&self.nonce)?.try_into().map_err(|_| anyhow!("bad wallet file"))?;
        let key = derive(passphrase, &salt, self.kdf.memory_kib, self.kdf.passes)?;
        let cipher = XChaCha20Poly1305::new_from_slice(key.as_ref()).map_err(|_| anyhow!("bad key"))?;
        let plain = Zeroizing::new(
            cipher
                .decrypt(
                    &XNonce::from(nonce),
                    chacha20poly1305::aead::Payload {
                        msg: &B64.decode(&self.ciphertext)?,
                        aad: self.address.as_bytes(),
                    },
                )
                .map_err(|_| anyhow!("wrong passphrase for wallet '{}' (or the file was changed)", self.name))?,
        );
        let mut secret = Zeroizing::new([0u8; 32]);
        anyhow::ensure!(plain.len() == 32, "bad wallet file");
        secret.copy_from_slice(&plain);
        // The address must match the key.
        let address = match self.family {
            Family::Evm => crate::evm::address_of(&secret)?,
            Family::Solana => crate::solana::address_of(&secret),
        };
        anyhow::ensure!(
            address == self.address,
            "wallet '{}' is damaged: its key does not match its address",
            self.name
        );
        Ok(secret)
    }
}

fn derive(passphrase: &str, salt: &[u8], memory_kib: u32, passes: u32) -> Result<Zeroizing<[u8; 32]>> {
    let params = Params::new(memory_kib, passes, 1, Some(32)).map_err(|e| anyhow!("bad key settings: {e}"))?;
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passphrase.as_bytes(), salt, key.as_mut())
        .map_err(|e| anyhow!("key derivation failed: {e}"))?;
    Ok(key)
}

fn parse_secret(family: Family, key: &str) -> Result<Zeroizing<[u8; 32]>> {
    let key = key.trim();
    let mut out = Zeroizing::new([0u8; 32]);
    match family {
        Family::Evm => {
            let hex = key.trim_start_matches("0x");
            let bytes = Zeroizing::new(decode_hex(hex).context("an EVM private key is 64 hex characters")?);
            anyhow::ensure!(bytes.len() == 32, "an EVM private key is 64 hex characters");
            out.copy_from_slice(&bytes);
        }
        Family::Solana => {
            let bytes: Zeroizing<Vec<u8>> = if key.starts_with('[') {
                Zeroizing::new(serde_json::from_str::<Vec<u8>>(key).context("not a solana-keygen key file")?)
            } else {
                Zeroizing::new(bs58::decode(key).into_vec().context("not a base58 Solana key")?)
            };
            match bytes.len() {
                // Keypair = seed (32) + public key (32): check they belong together.
                64 => {
                    out.copy_from_slice(&bytes[..32]);
                    let public = bs58::encode(&bytes[32..]).into_string();
                    anyhow::ensure!(crate::solana::address_of(&out) == public, "the key's two halves don't match");
                }
                32 => out.copy_from_slice(&bytes),
                n => bail!("a Solana key is 32 or 64 bytes, this one is {n}"),
            }
        }
    }
    Ok(out)
}

fn decode_hex(s: &str) -> Result<Vec<u8>> {
    anyhow::ensure!(s.len().is_multiple_of(2), "odd hex length");
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|_| anyhow!("not hex"))).collect()
}

fn check_name(name: &str) -> Result<()> {
    anyhow::ensure!(
        !name.is_empty() && name.len() <= 40 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
        "wallet names use letters, digits, - and _ (up to 40)"
    );
    Ok(())
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(&tmp)?.write_all(bytes)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

/// The passphrase: `$B4AI_WALLET_PASSPHRASE`, else asked on the terminal.
pub fn passphrase(prompt: &str) -> Result<Zeroizing<String>> {
    if let Ok(p) = std::env::var("B4AI_WALLET_PASSPHRASE") {
        return Ok(Zeroizing::new(p));
    }
    rpassword::prompt_password(prompt)
        .map(Zeroizing::new)
        .map_err(|_| anyhow!("the wallet is locked: set B4AI_WALLET_PASSPHRASE or run from a terminal"))
}

/// A passphrase for a new wallet: `$B4AI_WALLET_PASSPHRASE`, or typed twice.
pub fn new_passphrase() -> Result<Zeroizing<String>> {
    if let Ok(p) = std::env::var("B4AI_WALLET_PASSPHRASE") {
        return Ok(Zeroizing::new(p));
    }
    let first = Zeroizing::new(
        rpassword::prompt_password("New wallet passphrase: ")
            .map_err(|_| anyhow!("no terminal to type a passphrase (set B4AI_WALLET_PASSPHRASE)"))?,
    );
    let again = Zeroizing::new(rpassword::prompt_password("Type it again: ").map_err(|_| anyhow!("no terminal"))?);
    anyhow::ensure!(*first == *again, "the two passphrases are different");
    if first.is_empty() {
        eprintln!("warning: no passphrase; anyone who can read your files can use this wallet");
    }
    Ok(first)
}

/// A key to import: `$B4AI_WALLET_IMPORT_KEY`, or typed without echo.
pub fn secret_input(prompt: &str) -> Result<Zeroizing<String>> {
    if let Ok(k) = std::env::var("B4AI_WALLET_IMPORT_KEY") {
        return Ok(Zeroizing::new(k));
    }
    rpassword::prompt_password(prompt)
        .map(Zeroizing::new)
        .map_err(|_| anyhow!("no terminal (set B4AI_WALLET_IMPORT_KEY)"))
}

#[cfg(test)]
pub(crate) fn test_dir() -> PathBuf {
    let mut r = [0u8; 8];
    getrandom::fill(&mut r).unwrap();
    let p = std::env::temp_dir()
        .join(format!("b4ai-wallet-test-{}", r.iter().map(|b| format!("{b:02x}")).collect::<String>()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_unlock_and_wrong_passphrase() {
        let dir = test_dir();
        let ks = Keystore::open_in(&dir).unwrap();
        let w = ks.create("agent", Family::Evm, "correct horse").unwrap();
        assert!(w.address.starts_with("0x") && w.address.len() == 42);
        let s = ks.create("sol", Family::Solana, "pw").unwrap();
        assert!((32..=44).contains(&s.address.len()));

        let loaded = ks.load("agent").unwrap();
        assert!(loaded.unlock("correct horse").is_ok());
        assert!(loaded.unlock("wrong").unwrap_err().to_string().contains("wrong passphrase"));
        // The file holds no plain key.
        let raw = std::fs::read_to_string(dir.join("agent.wallet.json")).unwrap();
        assert!(!raw.contains("secret") && raw.contains("argon2id"));
        // First wallet of each family is selected for the agent.
        assert_eq!(ks.selected().evm.as_deref(), Some("agent"));
        assert_eq!(ks.selected().solana.as_deref(), Some("sol"));
        assert!(ks.create("agent", Family::Evm, "x").is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn import_known_keys() {
        let dir = test_dir();
        let ks = Keystore::open_in(&dir).unwrap();
        // Well-known test key (Hardhat/Anvil account 0).
        let w = ks
            .import("anvil", Family::Evm, "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80", "")
            .unwrap();
        assert_eq!(w.address, "0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266");
        // Solana: a 64-byte keypair whose halves don't match is refused.
        let bad = bs58::encode([1u8; 64]).into_string();
        assert!(ks.import("bad", Family::Solana, &bad, "").is_err());
        assert!(ks.import("../evil", Family::Evm, "00", "").is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn edited_address_is_detected() {
        let dir = test_dir();
        let ks = Keystore::open_in(&dir).unwrap();
        ks.create("w", Family::Evm, "pw").unwrap();
        let p = dir.join("w.wallet.json");
        let mut f: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        f["address"] = "0x0000000000000000000000000000000000000001".into();
        std::fs::write(&p, serde_json::to_vec(&f).unwrap()).unwrap();
        assert!(ks.load("w").unwrap().unlock("pw").is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
