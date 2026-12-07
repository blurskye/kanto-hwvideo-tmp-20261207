//! Authenticated credential envelopes and per-installation key custody.
use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use anyhow::{anyhow, ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use sha2::{Digest, Sha256};
#[cfg(not(test))]
use std::fs;
#[cfg(all(unix, not(test)))]
use std::io::Write;
use std::path::{Path, PathBuf};

pub(crate) const PREFIX: &str = "kanto-aes256gcm-v1:";
const NONCE_LEN: usize = 12;
const KEY_LEN: usize = 32;
const UNAVAILABLE: &str = "The credential vault key is unavailable.";

pub(crate) fn fallback_directory() -> Option<PathBuf> {
    dirs::config_dir().map(|root| root.join("kanto-vault"))
}

pub(crate) struct Vault(Aes256Gcm);

impl Vault {
    pub(crate) fn temporary() -> Self {
        Self(Aes256Gcm::new((&rand::random::<[u8; KEY_LEN]>()).into()))
    }

    pub(crate) fn open(file: &Path, data: &Path, has_ciphertext: bool) -> Result<Self> {
        let file = file.canonicalize()?;
        let id =
            data_encoding::HEXLOWER.encode(&Sha256::digest(file.as_os_str().as_encoded_bytes()));
        #[cfg(test)]
        {
            // File fixtures must be reopenable without touching the owner's keyring.
            let _ = (data, has_ciphertext);
            return Self::from_key(&Sha256::digest(id.as_bytes()));
        }
        #[cfg(not(test))]
        {
            let fallback = fallback_directory();
            // Once used, fallback custody stays authoritative even if a desktop
            // session subsequently starts a keyring.
            if let Some(path) = fallback.as_ref().filter(|path| path.exists()) {
                let path = path.canonicalize()?;
                ensure!(!path.starts_with(data.canonicalize()?), UNAVAILABLE);
                if let Some(key) = read_key(&path.join(&id))? {
                    return Ok(key);
                }
            }
            let entry = keyring::Entry::new("Kanto credential vault", &id);
            if let Ok(entry) = &entry {
                if let Ok(key) = entry.get_secret() {
                    return Self::from_key(&key);
                }
            }
            require_empty_vault_for_new_key(has_ciphertext)?;
            let bytes = rand::random::<[u8; KEY_LEN]>();
            if let Ok(entry) = entry {
                if matches!(entry.get_secret(), Err(keyring::Error::NoEntry))
                    && entry.set_secret(&bytes).is_ok()
                {
                    return Self::from_key(&bytes);
                }
            }
            #[cfg(not(unix))]
            anyhow::bail!(UNAVAILABLE);
            #[cfg(unix)]
            {
                use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
                let fallback = fallback.ok_or_else(|| anyhow!(UNAVAILABLE))?;
                // Check the existing platform config root before creating anything.
                let config = fallback.parent().ok_or_else(|| anyhow!(UNAVAILABLE))?;
                fs::create_dir_all(config)?;
                ensure!(
                    !config.canonicalize()?.starts_with(data.canonicalize()?),
                    UNAVAILABLE
                );
                fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(&fallback)?;
                let fallback = fallback.canonicalize()?;
                ensure!(!fallback.starts_with(data.canonicalize()?), UNAVAILABLE);
                let path = fallback.join(id);
                let mut pending = tempfile::NamedTempFile::new_in(&fallback)?;
                pending
                    .as_file()
                    .set_permissions(fs::Permissions::from_mode(0o600))?;
                pending.write_all(&bytes)?;
                pending.as_file().sync_all()?;
                match pending.persist_noclobber(&path) {
                    Ok(_) => {
                        fs::File::open(fallback)?.sync_all()?;
                        Self::from_key(&bytes)
                    }
                    Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                        read_key(&path)?.ok_or_else(|| anyhow!(UNAVAILABLE))
                    }
                    Err(_) => Err(anyhow!(UNAVAILABLE)),
                }
            }
        }
    }

    fn from_key(bytes: &[u8]) -> Result<Self> {
        Aes256Gcm::new_from_slice(bytes)
            .map(Self)
            .map_err(|_| anyhow!(UNAVAILABLE))
    }

    pub(crate) fn seal(&self, domain: &str, id: &str, text: &str) -> Result<String> {
        let nonce = rand::random::<[u8; NONCE_LEN]>();
        let aad = format!("{domain}\0{id}");
        let encrypted = self
            .0
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: text.as_bytes(),
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| anyhow!("Couldn't protect credential."))?;
        let mut envelope = nonce.to_vec();
        envelope.extend(encrypted);
        Ok(format!("{PREFIX}{}", STANDARD.encode(envelope)))
    }

    pub(crate) fn unseal(&self, domain: &str, id: &str, value: &str) -> Result<String> {
        let invalid = || anyhow!("Couldn't open protected credential.");
        let encoded = value.strip_prefix(PREFIX).ok_or_else(invalid)?;
        let bytes = STANDARD.decode(encoded).map_err(|_| invalid())?;
        let (nonce, ciphertext) = bytes.split_at_checked(NONCE_LEN).ok_or_else(invalid)?;
        let aad = format!("{domain}\0{id}");
        let plaintext = self
            .0
            .decrypt(
                Nonce::from_slice(nonce),
                Payload {
                    msg: ciphertext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| invalid())?;
        String::from_utf8(plaintext).map_err(|_| invalid())
    }
}

#[cfg(not(test))]
fn read_key(path: &Path) -> Result<Option<Vault>> {
    use std::io::Read;

    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(
            rustix::fs::OFlags::NOFOLLOW.bits() as i32 | rustix::fs::OFlags::NONBLOCK.bits() as i32,
        );
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(anyhow!(UNAVAILABLE)),
    };
    let meta = file.metadata().map_err(|_| anyhow!(UNAVAILABLE))?;
    ensure!(meta.is_file() && meta.len() == KEY_LEN as u64, UNAVAILABLE);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        ensure!(
            meta.permissions().mode() & 0o777 == 0o600 && meta.nlink() == 1,
            UNAVAILABLE
        );
    }
    let mut key = Vec::with_capacity(KEY_LEN);
    file.take((KEY_LEN + 1) as u64)
        .read_to_end(&mut key)
        .map_err(|_| anyhow!(UNAVAILABLE))?;
    Ok(Some(Vault::from_key(&key)?))
}

fn require_empty_vault_for_new_key(has_ciphertext: bool) -> Result<()> {
    anyhow::ensure!(!has_ciphertext, UNAVAILABLE);
    Ok(())
}

/// Historical placeholders have no usable credential behind them.
pub(crate) fn is_placeholder(value: &str) -> bool {
    value.starts_with("bootstrap://") || value.starts_with("keyring://")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_key_cannot_be_recreated_over_ciphertext() {
        let old = Vault::temporary();
        let sealed = old.seal("value", "named.token", "private-fixture").unwrap();
        let error = require_empty_vault_for_new_key(sealed.starts_with(PREFIX)).unwrap_err();
        assert_eq!(error.to_string(), UNAVAILABLE);
        assert!(Vault::temporary()
            .unseal("value", "named.token", &sealed)
            .is_err());
        assert!(require_empty_vault_for_new_key(false).is_ok());
    }
}
