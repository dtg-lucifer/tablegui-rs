use crate::models::{EncryptionMethod, VaultData};
use crate::settings::app_config_dir;
use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use chacha20poly1305::{
    ChaCha20Poly1305, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use ed25519_dalek::{SigningKey, VerifyingKey};
use hkdf::Hkdf;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use ssh_key::{LineEnding, PrivateKey as SshPrivateKey, PublicKey as SshPublicKey, private::KeypairData};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use x25519_dalek::{EphemeralSecret, PublicKey as X25519PublicKey, StaticSecret};
use zeroize::Zeroizing;

const VAULT_FILE_NAME: &str = "connections.vault.json";
const LOCAL_ED25519_KEY_NAME: &str = "manual_ed25519.key";
const VAULT_VERSION: u32 = 1;
const HKDF_INFO: &[u8] = b"rstablegui-vault-v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncryptedVaultFile {
    pub version: u32,
    pub method: EncryptionMethod,
    #[serde(default)]
    pub ephemeral_pub_hex: Option<String>,
    #[serde(default)]
    pub salt_hex: Option<String>,
    #[serde(default)]
    pub nonce_hex: Option<String>,
    #[serde(default)]
    pub ciphertext_b64: Option<String>,
    #[serde(default)]
    pub pgp_armored: Option<String>,
}

#[derive(Debug, Clone)]
pub enum UnlockSecret {
    None,
    SshPassphrase(Zeroizing<String>),
    Ed25519PrivateHex(Zeroizing<String>),
    GpgPassphrase(Zeroizing<String>),
}

#[derive(Debug, Clone)]
pub struct SshKeyCandidate {
    pub private_path: PathBuf,
    pub public_path: PathBuf,
    pub comment: String,
    pub is_encrypted: bool,
}

#[derive(Debug, Clone)]
pub struct GpgKeyCandidate {
    pub fingerprint: String,
    pub uid: String,
}

pub fn vault_path() -> PathBuf {
    app_config_dir().join(VAULT_FILE_NAME)
}

pub fn local_ed25519_key_path() -> PathBuf {
    app_config_dir().join(LOCAL_ED25519_KEY_NAME)
}

pub fn vault_exists() -> bool {
    vault_path().exists()
}

pub fn read_vault_header() -> Result<EncryptedVaultFile> {
    let path = vault_path();
    let raw = fs::read_to_string(&path)
        .with_context(|| format!("Failed to read vault file {}", path.display()))?;
    let vault: EncryptedVaultFile =
        serde_json::from_str(&raw).context("Failed to parse encrypted vault metadata")?;
    Ok(vault)
}

fn write_secure_file(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

/// Generates a fresh Ed25519 keypair, returning `(private_seed_hex, public_key_hex)`.
pub fn generate_ed25519_keypair() -> (Zeroizing<String>, String) {
    let mut seed = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut seed);
    let signing = SigningKey::from_bytes(&seed);
    let verifying = signing.verifying_key();
    let priv_hex = Zeroizing::new(hex::encode(signing.to_bytes()));
    let pub_hex = hex::encode(verifying.to_bytes());
    (priv_hex, pub_hex)
}

/// Validates a 32-byte Ed25519 private seed hex (64 hex chars) and returns the public key hex.
pub fn derive_ed25519_public_hex(private_hex: &str) -> Result<String> {
    let bytes = hex::decode(private_hex.trim()).context("Invalid Ed25519 hex key")?;
    if bytes.len() != 32 {
        bail!(
            "Ed25519 private seed must be exactly 32 bytes (64 hex chars), got {} bytes",
            bytes.len()
        );
    }
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&bytes);
    let signing = SigningKey::from_bytes(&arr);
    Ok(hex::encode(signing.verifying_key().to_bytes()))
}

pub fn save_local_ed25519_key(private_hex: &str) -> Result<PathBuf> {
    let _ = derive_ed25519_public_hex(private_hex)?;
    let path = local_ed25519_key_path();
    write_secure_file(&path, private_hex.trim().as_bytes())?;
    Ok(path)
}

pub fn load_local_ed25519_key() -> Option<Zeroizing<String>> {
    let path = local_ed25519_key_path();
    fs::read_to_string(path)
        .ok()
        .map(|s| Zeroizing::new(s.trim().to_string()))
}

pub fn remove_local_ed25519_key() {
    let _ = fs::remove_file(local_ed25519_key_path());
}

/// Discover Ed25519 SSH keys in `~/.ssh/`.
pub fn discover_ssh_ed25519_keys() -> Vec<SshKeyCandidate> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let ssh_dir = home.join(".ssh");
    let Ok(entries) = fs::read_dir(&ssh_dir) else {
        return Vec::new();
    };
    let mut candidates = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("pub") {
            let Ok(pub_str) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(pub_key) = SshPublicKey::from_openssh(&pub_str) else {
                continue;
            };
            if !pub_key.algorithm().is_ed25519() {
                continue;
            }
            let priv_path = path.with_extension("");
            if !priv_path.exists() {
                continue;
            }
            let is_encrypted = fs::read_to_string(&priv_path)
                .ok()
                .and_then(|s| SshPrivateKey::from_openssh(&s).ok())
                .map(|k| k.is_encrypted())
                .unwrap_or(false);
            candidates.push(SshKeyCandidate {
                private_path: priv_path,
                public_path: path,
                comment: pub_key.comment().to_string(),
                is_encrypted,
            });
        }
    }
    candidates
}

/// Generates a dedicated OpenSSH Ed25519 keypair in `~/.ssh/rstablegui_ed25519`.
pub fn generate_ssh_ed25519_key(passphrase: Option<&str>) -> Result<SshKeyCandidate> {
    let home = dirs::home_dir().ok_or_else(|| anyhow!("Could not locate home directory"))?;
    let ssh_dir = home.join(".ssh");
    fs::create_dir_all(&ssh_dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&ssh_dir, fs::Permissions::from_mode(0o700))?;
    }

    let priv_path = ssh_dir.join("rstablegui_ed25519");
    let pub_path = ssh_dir.join("rstablegui_ed25519.pub");

    let mut seed = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut seed);
    let keypair = ssh_key::private::Ed25519Keypair::from_seed(&seed);
    let mut priv_key = SshPrivateKey::new(KeypairData::Ed25519(keypair), "rstablegui-vault")
        .context("Failed to construct OpenSSH private key")?;

    if let Some(pass) = passphrase.filter(|p| !p.is_empty()) {
        priv_key = priv_key
            .encrypt(&mut rand::rngs::OsRng, pass.as_bytes())
            .context("Failed to encrypt SSH key with passphrase")?;
    }

    let priv_pem = priv_key
        .to_openssh(LineEnding::LF)
        .context("Failed to serialize OpenSSH private key")?;
    let pub_openssh = priv_key
        .public_key()
        .to_openssh()
        .context("Failed to serialize OpenSSH public key")?;

    write_secure_file(&priv_path, priv_pem.as_bytes())?;
    fs::write(&pub_path, format!("{pub_openssh}\n"))?;

    Ok(SshKeyCandidate {
        private_path: priv_path,
        public_path: pub_path,
        comment: "rstablegui-vault".to_string(),
        is_encrypted: passphrase.is_some_and(|p| !p.is_empty()),
    })
}

/// Discover GPG secret keys via `gpg --list-secret-keys --with-colons`.
pub fn discover_gpg_keys() -> Vec<GpgKeyCandidate> {
    let Ok(output) = Command::new("gpg")
        .args(["--list-secret-keys", "--with-colons"])
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut keys = Vec::new();
    let mut current_fpr: Option<String> = None;
    let mut in_sec = false;

    for line in stdout.lines() {
        let fields: Vec<&str> = line.split(':').collect();
        if fields.is_empty() {
            continue;
        }
        match fields[0] {
            "sec" => {
                in_sec = true;
                current_fpr = None;
            }
            "fpr" if in_sec && current_fpr.is_none() => {
                if let Some(fpr) = fields.get(9) {
                    current_fpr = Some((*fpr).to_string());
                }
            }
            "uid" if in_sec => {
                if let (Some(fpr), Some(uid)) = (current_fpr.take(), fields.get(9)) {
                    keys.push(GpgKeyCandidate {
                        fingerprint: fpr,
                        uid: (*uid).to_string(),
                    });
                    in_sec = false;
                }
            }
            _ => {}
        }
    }
    keys
}

pub fn gpg_available() -> bool {
    Command::new("gpg")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn ed25519_pub_to_x25519(pub_bytes: &[u8; 32]) -> Result<X25519PublicKey> {
    let verifying = VerifyingKey::from_bytes(pub_bytes)
        .map_err(|e| anyhow!("Invalid Ed25519 public key: {e}"))?;
    Ok(X25519PublicKey::from(verifying.to_montgomery().to_bytes()))
}

fn ed25519_seed_to_x25519(seed: &[u8; 32]) -> StaticSecret {
    let signing = SigningKey::from_bytes(seed);
    StaticSecret::from(signing.to_scalar_bytes())
}

fn encrypt_with_ed25519_pub(
    method: EncryptionMethod,
    recipient_ed25519_pub: &[u8; 32],
    plaintext: &[u8],
) -> Result<EncryptedVaultFile> {
    let recipient_x25519 = ed25519_pub_to_x25519(recipient_ed25519_pub)?;
    let ephemeral_secret = EphemeralSecret::random_from_rng(rand::rngs::OsRng);
    let ephemeral_pub = X25519PublicKey::from(&ephemeral_secret);
    let shared_secret = ephemeral_secret.diffie_hellman(&recipient_x25519);

    let mut salt = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut salt);

    let hk = Hkdf::<Sha256>::new(Some(&salt), shared_secret.as_bytes());
    let mut aead_key = Zeroizing::new([0u8; 32]);
    hk.expand(HKDF_INFO, aead_key.as_mut())
        .map_err(|_| anyhow!("HKDF key expansion failed"))?;

    let mut nonce_bytes = [0u8; 12];
    rand::rngs::OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);

    let aad = serde_json::to_vec(&method)?;
    let cipher = ChaCha20Poly1305::new_from_slice(aead_key.as_ref())
        .map_err(|_| anyhow!("Cipher initialization failed"))?;
    let ciphertext = cipher
        .encrypt(
            nonce,
            Payload {
                msg: plaintext,
                aad: &aad,
            },
        )
        .map_err(|_| anyhow!("Vault encryption failed"))?;

    Ok(EncryptedVaultFile {
        version: VAULT_VERSION,
        method,
        ephemeral_pub_hex: Some(hex::encode(ephemeral_pub.as_bytes())),
        salt_hex: Some(hex::encode(salt)),
        nonce_hex: Some(hex::encode(nonce_bytes)),
        ciphertext_b64: Some(B64.encode(ciphertext)),
        pgp_armored: None,
    })
}

fn decrypt_with_ed25519_seed(
    vault: &EncryptedVaultFile,
    seed: &[u8; 32],
) -> Result<Vec<u8>> {
    let eph_hex = vault
        .ephemeral_pub_hex
        .as_deref()
        .ok_or_else(|| anyhow!("Missing ephemeral public key in vault"))?;
    let salt_hex = vault
        .salt_hex
        .as_deref()
        .ok_or_else(|| anyhow!("Missing salt in vault"))?;
    let nonce_hex = vault
        .nonce_hex
        .as_deref()
        .ok_or_else(|| anyhow!("Missing nonce in vault"))?;
    let ct_b64 = vault
        .ciphertext_b64
        .as_deref()
        .ok_or_else(|| anyhow!("Missing ciphertext in vault"))?;

    let eph_bytes: [u8; 32] = hex::decode(eph_hex)?
        .try_into()
        .map_err(|_| anyhow!("Invalid ephemeral public key length"))?;
    let salt = hex::decode(salt_hex)?;
    let nonce_bytes = hex::decode(nonce_hex)?;
    let ciphertext = B64.decode(ct_b64)?;

    let static_secret = ed25519_seed_to_x25519(seed);
    let ephemeral_pub = X25519PublicKey::from(eph_bytes);
    let shared_secret = static_secret.diffie_hellman(&ephemeral_pub);

    let hk = Hkdf::<Sha256>::new(Some(&salt), shared_secret.as_bytes());
    let mut aead_key = Zeroizing::new([0u8; 32]);
    hk.expand(HKDF_INFO, aead_key.as_mut())
        .map_err(|_| anyhow!("HKDF key expansion failed"))?;

    let aad = serde_json::to_vec(&vault.method)?;
    let cipher = ChaCha20Poly1305::new_from_slice(aead_key.as_ref())
        .map_err(|_| anyhow!("Cipher initialization failed"))?;
    let nonce = Nonce::from_slice(&nonce_bytes);
    let plaintext = cipher
        .decrypt(
            nonce,
            Payload {
                msg: &ciphertext,
                aad: &aad,
            },
        )
        .map_err(|_| anyhow!("Decryption failed: wrong key or corrupted vault"))?;

    Ok(plaintext)
}

fn ssh_public_key_bytes(pub_path: &str) -> Result<[u8; 32]> {
    let raw = fs::read_to_string(pub_path)
        .with_context(|| format!("Failed to read SSH public key {}", pub_path))?;
    let pub_key = SshPublicKey::from_openssh(&raw)
        .map_err(|e| anyhow!("Invalid OpenSSH public key: {e}"))?;
    let ed = pub_key
        .key_data()
        .ed25519()
        .ok_or_else(|| anyhow!("Selected SSH key is not an Ed25519 key"))?;
    Ok(ed.0)
}

fn ssh_private_seed_bytes(priv_path: &str, passphrase: Option<&str>) -> Result<[u8; 32]> {
    let raw = fs::read_to_string(priv_path)
        .with_context(|| format!("Failed to read SSH private key {}", priv_path))?;
    let mut priv_key = SshPrivateKey::from_openssh(&raw)
        .map_err(|e| anyhow!("Invalid OpenSSH private key: {e}"))?;
    if priv_key.is_encrypted() {
        let pass = passphrase.ok_or_else(|| anyhow!("SSH key is encrypted; passphrase required"))?;
        priv_key = priv_key
            .decrypt(pass.as_bytes())
            .map_err(|_| anyhow!("Incorrect SSH key passphrase"))?;
    }
    let ed = priv_key
        .key_data()
        .ed25519()
        .ok_or_else(|| anyhow!("Selected SSH private key is not an Ed25519 key"))?;
    Ok(ed.private.to_bytes())
}

fn gpg_encrypt(
    recipient: &str,
    symmetric: bool,
    passphrase: Option<&str>,
    plaintext: &[u8],
) -> Result<String> {
    let mut cmd = Command::new("gpg");
    cmd.args(["--batch", "--yes", "--armor"]);
    if symmetric {
        let pass = passphrase
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("Passphrase is required for GPG symmetric encryption"))?;
        cmd.args([
            "--pinentry-mode",
            "loopback",
            "--passphrase-fd",
            "0",
            "--symmetric",
        ]);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().context("Failed to launch gpg")?;
        if let Some(mut stdin) = child.stdin.take() {
            writeln!(stdin, "{pass}")?;
            stdin.write_all(plaintext)?;
        }
        let out = child.wait_with_output()?;
        if !out.status.success() {
            bail!(
                "GPG symmetric encryption failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        Ok(String::from_utf8(out.stdout)?)
    } else {
        cmd.args(["--trust-model", "always", "--encrypt", "--recipient", recipient]);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().context("Failed to launch gpg")?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(plaintext)?;
        }
        let out = child.wait_with_output()?;
        if !out.status.success() {
            bail!(
                "GPG encryption failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        Ok(String::from_utf8(out.stdout)?)
    }
}

fn gpg_decrypt(armored: &str, passphrase: Option<&str>) -> Result<Vec<u8>> {
    let mut cmd = Command::new("gpg");
    cmd.args(["--batch", "--yes", "--decrypt"]);
    if let Some(pass) = passphrase.filter(|s| !s.is_empty()) {
        cmd.args(["--pinentry-mode", "loopback", "--passphrase-fd", "0"]);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().context("Failed to launch gpg")?;
        if let Some(mut stdin) = child.stdin.take() {
            writeln!(stdin, "{pass}")?;
            stdin.write_all(armored.as_bytes())?;
        }
        let out = child.wait_with_output()?;
        if !out.status.success() {
            bail!(
                "GPG decryption failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        Ok(out.stdout)
    } else {
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().context("Failed to launch gpg")?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(armored.as_bytes())?;
        }
        let out = child.wait_with_output()?;
        if !out.status.success() {
            bail!(
                "GPG decryption failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        Ok(out.stdout)
    }
}

/// Encrypts `VaultData` according to `method` and saves it to `connections.vault.json`.
pub fn encrypt_and_save_vault(
    method: &EncryptionMethod,
    data: &VaultData,
    passphrase_for_gpg_symmetric: Option<&str>,
) -> Result<()> {
    let plaintext = serde_json::to_vec_pretty(data)?;
    let vault_file = encrypt_vault_payload(method, &plaintext, passphrase_for_gpg_symmetric)?;
    let serialized = serde_json::to_string_pretty(&vault_file)?;
    write_secure_file(&vault_path(), serialized.as_bytes())?;
    Ok(())
}

pub fn encrypt_vault_payload(
    method: &EncryptionMethod,
    plaintext: &[u8],
    passphrase_for_gpg_symmetric: Option<&str>,
) -> Result<EncryptedVaultFile> {
    match method {
        EncryptionMethod::Ssh {
            public_key_path, ..
        } => {
            let pub_bytes = ssh_public_key_bytes(public_key_path)?;
            encrypt_with_ed25519_pub(method.clone(), &pub_bytes, plaintext)
        }
        EncryptionMethod::Ed25519Manual { public_key_hex, .. } => {
            let pub_bytes: [u8; 32] = hex::decode(public_key_hex.trim())?
                .try_into()
                .map_err(|_| anyhow!("Invalid Ed25519 public key length"))?;
            encrypt_with_ed25519_pub(method.clone(), &pub_bytes, plaintext)
        }
        EncryptionMethod::Gpg {
            fingerprint,
            recipient,
            symmetric,
        } => {
            let target = if !fingerprint.is_empty() {
                fingerprint.as_str()
            } else {
                recipient.as_str()
            };
            let armored = gpg_encrypt(target, *symmetric, passphrase_for_gpg_symmetric, plaintext)?;
            Ok(EncryptedVaultFile {
                version: VAULT_VERSION,
                method: method.clone(),
                ephemeral_pub_hex: None,
                salt_hex: None,
                nonce_hex: None,
                ciphertext_b64: None,
                pgp_armored: Some(armored),
            })
        }
    }
}

/// Attempts to decrypt the vault using `secret` (or local unencrypted keys when applicable).
pub fn decrypt_vault(vault: &EncryptedVaultFile, secret: &UnlockSecret) -> Result<VaultData> {
    let plaintext = decrypt_vault_payload(vault, secret)?;
    let data: VaultData =
        serde_json::from_slice(&plaintext).context("Corrupted decrypted vault JSON")?;
    Ok(data)
}

pub fn decrypt_vault_payload(
    vault: &EncryptedVaultFile,
    secret: &UnlockSecret,
) -> Result<Vec<u8>> {
    match &vault.method {
        EncryptionMethod::Ssh {
            private_key_path, ..
        } => {
            let pass = match secret {
                UnlockSecret::SshPassphrase(p) => Some(p.as_str()),
                _ => None,
            };
            let seed = ssh_private_seed_bytes(private_key_path, pass)?;
            decrypt_with_ed25519_seed(vault, &seed)
        }
        EncryptionMethod::Ed25519Manual {
            store_private_locally,
            ..
        } => {
            let priv_hex = match secret {
                UnlockSecret::Ed25519PrivateHex(h) if !h.trim().is_empty() => h.clone(),
                _ if *store_private_locally => load_local_ed25519_key()
                    .ok_or_else(|| anyhow!("Local Ed25519 keyfile not found; enter key manually"))?,
                _ => bail!("Manual Ed25519 private key hex is required to unlock the vault"),
            };
            let bytes = hex::decode(priv_hex.trim()).context("Invalid Ed25519 private key hex")?;
            let seed: [u8; 32] = bytes
                .try_into()
                .map_err(|_| anyhow!("Ed25519 private key must be 32 bytes (64 hex chars)"))?;
            decrypt_with_ed25519_seed(vault, &seed)
        }
        EncryptionMethod::Gpg { .. } => {
            let armored = vault
                .pgp_armored
                .as_deref()
                .ok_or_else(|| anyhow!("Missing PGP armored payload in vault"))?;
            let pass = match secret {
                UnlockSecret::GpgPassphrase(p) => Some(p.as_str()),
                _ => None,
            };
            gpg_decrypt(armored, pass)
        }
    }
}

/// Checks whether the vault can be auto-unlocked on startup without prompting the user.
pub fn try_auto_unlock() -> Option<(EncryptedVaultFile, VaultData, UnlockSecret)> {
    let vault = read_vault_header().ok()?;
    match &vault.method {
        EncryptionMethod::Ssh {
            private_key_path, ..
        } => {
            let raw = fs::read_to_string(private_key_path).ok()?;
            let key = SshPrivateKey::from_openssh(&raw).ok()?;
            if key.is_encrypted() {
                return None;
            }
            let data = decrypt_vault(&vault, &UnlockSecret::None).ok()?;
            Some((vault, data, UnlockSecret::None))
        }
        EncryptionMethod::Ed25519Manual {
            store_private_locally: true,
            ..
        } => {
            let local_key = load_local_ed25519_key()?;
            let secret = UnlockSecret::Ed25519PrivateHex(local_key);
            let data = decrypt_vault(&vault, &secret).ok()?;
            Some((vault, data, secret))
        }
        EncryptionMethod::Gpg {
            symmetric: false, ..
        } => {
            let data = decrypt_vault(&vault, &UnlockSecret::None).ok()?;
            Some((vault, data, UnlockSecret::None))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ConnectionConfig, DbDriver};

    #[test]
    fn ed25519_manual_encrypt_decrypt_roundtrip() {
        let (priv_hex, pub_hex) = generate_ed25519_keypair();
        let method = EncryptionMethod::Ed25519Manual {
            public_key_hex: pub_hex,
            key_label: "test-key".into(),
            store_private_locally: false,
        };
        let mut data = VaultData::default();
        data.groups.push("Production".into());
        let mut conn = ConnectionConfig::new(DbDriver::Postgres);
        conn.password = "super-secret-password".into();
        data.connections.push(conn);

        let plaintext = serde_json::to_vec(&data).unwrap();
        let encrypted = encrypt_vault_payload(&method, &plaintext, None).unwrap();
        assert!(encrypted.ciphertext_b64.is_some());

        let decrypted =
            decrypt_vault(&encrypted, &UnlockSecret::Ed25519PrivateHex(priv_hex)).unwrap();
        assert_eq!(decrypted.connections.len(), 1);
        assert_eq!(decrypted.connections[0].password, "super-secret-password");

        // Wrong key must fail
        let (wrong_priv, _) = generate_ed25519_keypair();
        assert!(decrypt_vault(&encrypted, &UnlockSecret::Ed25519PrivateHex(wrong_priv)).is_err());
    }

    #[test]
    fn ssh_ed25519_encrypt_decrypt_roundtrip() {
        let dir = std::env::temp_dir().join(format!("rstablegui_ssh_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let priv_path = dir.join("id_ed25519");
        let pub_path = dir.join("id_ed25519.pub");

        let mut seed = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut seed);
        let keypair = ssh_key::private::Ed25519Keypair::from_seed(&seed);
        let priv_key = SshPrivateKey::new(KeypairData::Ed25519(keypair), "test")
            .unwrap()
            .encrypt(&mut rand::rngs::OsRng, b"pass123")
            .unwrap();
        fs::write(&priv_path, priv_key.to_openssh(LineEnding::LF).unwrap()).unwrap();
        fs::write(&pub_path, priv_key.public_key().to_openssh().unwrap()).unwrap();

        let method = EncryptionMethod::Ssh {
            public_key_path: pub_path.to_string_lossy().to_string(),
            private_key_path: priv_path.to_string_lossy().to_string(),
            key_comment: "test".into(),
        };
        let mut data = VaultData::default();
        let mut conn = ConnectionConfig::new(DbDriver::Redis);
        conn.password = "redis-secret".into();
        data.connections.push(conn);

        let pt = serde_json::to_vec(&data).unwrap();
        let enc = encrypt_vault_payload(&method, &pt, None).unwrap();

        // Wrong passphrase must fail
        assert!(
            decrypt_vault(&enc, &UnlockSecret::SshPassphrase(Zeroizing::new("wrong".into())))
                .is_err()
        );
        // Correct passphrase must succeed
        let dec =
            decrypt_vault(&enc, &UnlockSecret::SshPassphrase(Zeroizing::new("pass123".into())))
                .unwrap();
        assert_eq!(dec.connections[0].password, "redis-secret");

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    #[ignore = "screenshot helper triggered explicitly"]
    fn seed_demo_vault_in_xdg_config() {
        let (priv_hex, pub_hex) = generate_ed25519_keypair();
        save_local_ed25519_key(&priv_hex).unwrap();
        let method = EncryptionMethod::Ed25519Manual {
            public_key_hex: pub_hex,
            key_label: "demo-screenshot".into(),
            store_private_locally: true,
        };
        let mut data = VaultData::default();
        data.groups = vec!["Production".into()];

        let mut pg = ConnectionConfig::new(DbDriver::Postgres);
        pg.name = "Launchcommerce Local DB".into();
        pg.host = "localhost".into();
        pg.port = 5434;
        pg.database = "launchcommerce".into();
        pg.tags = vec!["local".into()];

        let mut prod = ConnectionConfig::new(DbDriver::Postgres);
        prod.name = "Primary Postgres".into();
        prod.group = "Production".into();
        prod.host = "db.internal.prod".into();
        prod.database = "core_app".into();
        prod.tags = vec!["production".into()];
        prod.color = "#991b1b".into();
        prod.read_only = true;

        let mut rd = ConnectionConfig::new(DbDriver::Redis);
        rd.name = "Session Cache".into();
        rd.group = "Production".into();
        rd.host = "redis.internal.prod".into();
        rd.tags = vec!["cache".into()];

        let mut sq = ConnectionConfig::new(DbDriver::Sqlite);
        sq.name = "Local Analytics SQLite".into();
        sq.database = "./analytics.db".into();

        data.connections = vec![pg, sq, prod, rd];
        let pt = serde_json::to_vec(&data).unwrap();
        let enc = encrypt_vault_payload(&method, &pt, None).unwrap();
        let vp = vault_path();
        if let Some(p) = vp.parent() {
            fs::create_dir_all(p).unwrap();
        }
        fs::write(vp, serde_json::to_vec_pretty(&enc).unwrap()).unwrap();
    }
}
