//! SSH setup discovery and write-only import in the daemon's own home.
use super::{query_failure, validate_definition, Failure, NamedSecrets};
use crate::{identity::Principal, storage::db::queries::credentials::named as queries};
use base64::{engine::general_purpose::STANDARD, Engine};
use kanto_contracts::secrets::{
    SaveSecretRequest, SecretDefinition, SecretInput, SecretMetadata, SecretOwner, SshKeyCandidate,
    SshKeyImport, SshKeySelection,
};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

const MAX_FILE_BYTES: u64 = 64 * 1024;
const MAX_IMPORT_KEYS: usize = 128;
const OPENSSH_HEADER: &str = "-----BEGIN OPENSSH PRIVATE KEY-----";

impl NamedSecrets {
    async fn authorize_ssh_setup(&self, principal: &Principal) -> Result<(), Failure> {
        let mut tx = self.database.transaction().await.map_err(query_failure)?;
        queries::authorize(&mut tx, principal.user_id(), None, true)
            .await
            .map_err(query_failure)?;
        tx.commit().await.map_err(query_failure)
    }

    /// Discover SSH identities on the daemon, never returning private key contents.
    pub async fn list_ssh_keys(
        &self,
        principal: &Principal,
    ) -> Result<Vec<SshKeyCandidate>, Failure> {
        self.authorize_ssh_setup(principal).await?;
        tokio::task::spawn_blocking(|| {
            let Some(home) = dirs::home_dir() else {
                return Ok(Vec::new());
            };
            list(&home.join(".ssh")).map_err(|_| Failure::Unavailable)
        })
        .await
        .map_err(|_| Failure::Unavailable)?
    }

    /// Import selected identities into the vault without accepting key values over the wire.
    pub async fn import_ssh_keys(
        &self,
        principal: &Principal,
        keys: Vec<SshKeySelection>,
        now: i64,
    ) -> Result<SshKeyImport, Failure> {
        self.authorize_ssh_setup(principal).await?;
        if keys.is_empty() {
            return Ok(SshKeyImport::default());
        }
        let home = dirs::home_dir().ok_or(Failure::Unavailable)?;
        self.import_from(principal, home.join(".ssh"), keys, now)
            .await
    }

    pub(in crate::credentials::named) async fn import_from(
        &self,
        principal: &Principal,
        ssh: PathBuf,
        keys: Vec<SshKeySelection>,
        now: i64,
    ) -> Result<SshKeyImport, Failure> {
        if keys.len() > MAX_IMPORT_KEYS {
            return Err(Failure::Invalid);
        }
        let requests = tokio::task::spawn_blocking(move || {
            let ssh = ssh.canonicalize().map_err(|_| Failure::Invalid)?;
            keys.into_iter()
                .map(|key| {
                    let definition = SecretDefinition {
                        name: key.name,
                        metadata: Some(SecretMetadata::Ssh),
                        owner: SecretOwner::You,
                        consumers: Vec::new(),
                        expires_at: None,
                    };
                    validate_definition(&definition, now)?;
                    let path = Path::new(&key.path);
                    if path.parent() != Some(ssh.as_path()) || !key_filename(path) {
                        return Err(Failure::Invalid);
                    }
                    let value = read_regular(path)
                        .ok()
                        .filter(|value| private_key(value).is_some())
                        .ok_or(Failure::Invalid)?;
                    Ok(SaveSecretRequest {
                        id: uuid::Uuid::new_v4().to_string(),
                        expected_revision: None,
                        definition,
                        replacement: Some(SecretInput::new(value)),
                    })
                })
                .collect::<Result<Vec<_>, _>>()
        })
        .await
        .map_err(|_| Failure::Unavailable)??;
        let mut outcome = SshKeyImport::default();
        for request in requests {
            let name = request.definition.name.clone();
            if self
                .save_inner(principal, request, now, true)
                .await?
                .is_some()
            {
                outcome.imported.push(name);
            } else {
                outcome.skipped.push(name);
            }
        }
        Ok(outcome)
    }
}

fn list(ssh: &Path) -> io::Result<Vec<SshKeyCandidate>> {
    let ssh = match ssh.canonicalize() {
        Ok(ssh) => ssh,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let hosts = read_regular(&ssh.join("config"))
        .map(|config| identity_hosts(&ssh, &config))
        .unwrap_or_default();
    let mut keys = Vec::new();
    for entry in fs::read_dir(&ssh)? {
        let entry = entry?;
        let path = entry.path();
        if !key_filename(&path) {
            continue;
        }
        let Some(path_text) = path.to_str() else {
            continue;
        };
        let Some(encrypted) = read_regular(&path)
            .ok()
            .and_then(|value| private_key(&value))
        else {
            continue;
        };
        let filename = entry.file_name();
        let label = hosts.get(&path).map(String::as_str).unwrap_or_else(|| {
            // The full path was checked for UTF-8 above.
            filename.to_str().unwrap_or("key")
        });
        keys.push(SshKeyCandidate {
            path: path_text.into(),
            suggested_name: suggested_name(label),
            encrypted,
        });
    }
    keys.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    Ok(keys)
}

fn key_filename(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            let name = name.to_ascii_lowercase();
            !name.ends_with(".pub") && !name.starts_with("known_hosts") && name != "config"
        })
}

fn read_regular(path: &Path) -> io::Result<String> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut value = String::new();
    file.take(MAX_FILE_BYTES + 1).read_to_string(&mut value)?;
    if value.len() as u64 > MAX_FILE_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(value)
}

/// Return whether the OpenSSH cipher or PEM headers say this key is encrypted.
fn private_key(value: &str) -> Option<bool> {
    let mut lines = value.lines();
    match lines.next()? {
        OPENSSH_HEADER => {
            let encoded: String = lines
                .take_while(|line| !line.starts_with("-----END "))
                .collect();
            let cipher = STANDARD.decode(encoded).ok().and_then(|decoded| {
                let payload = decoded.strip_prefix(b"openssh-key-v1\0")?;
                let size = u32::from_be_bytes(payload.get(..4)?.try_into().ok()?) as usize;
                let cipher = payload.get(4..)?.get(..size)?;
                Some(cipher != b"none")
            });
            Some(cipher.unwrap_or(false))
        }
        "-----BEGIN ENCRYPTED PRIVATE KEY-----" => Some(true),
        "-----BEGIN PRIVATE KEY-----"
        | "-----BEGIN RSA PRIVATE KEY-----"
        | "-----BEGIN DSA PRIVATE KEY-----"
        | "-----BEGIN EC PRIVATE KEY-----" => {
            Some(lines.any(|line| {
                line.trim() == "Proc-Type: 4,ENCRYPTED" || line.starts_with("DEK-Info:")
            }))
        }
        _ => None,
    }
}

fn suggested_name(label: &str) -> String {
    let stem: String = label
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .take(56)
        .collect();
    format!("{stem}_SSH_KEY")
}

fn identity_hosts(ssh: &Path, config: &str) -> BTreeMap<PathBuf, String> {
    let mut hosts = BTreeMap::new();
    let mut host = None;
    for line in config.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        let Some((directive, tail)) = line.split_once(|ch: char| ch.is_whitespace() || ch == '=')
        else {
            continue;
        };
        let tail = tail.trim_start_matches(|ch: char| ch.is_whitespace() || ch == '=');
        if directive.eq_ignore_ascii_case("host") {
            host = tail
                .split_whitespace()
                .next()
                .filter(|name| !name.contains(['*', '?', '!', '#']));
        } else if directive.eq_ignore_ascii_case("match") {
            host = None;
        } else if directive.eq_ignore_ascii_case("identityfile") {
            let Some(host) = host else { continue };
            let value = if let Some(tail) = tail.strip_prefix('"') {
                tail.split_once('"').map(|(value, _)| value)
            } else {
                tail.split_whitespace().next()
            };
            let Some(value) = value.filter(|value| !value.is_empty()) else {
                continue;
            };
            let path = if let Some(relative) = value.strip_prefix("~/.ssh/") {
                ssh.join(relative)
            } else {
                let path = Path::new(value);
                if path.is_absolute() {
                    path.to_owned()
                } else {
                    let Some(home) = ssh.parent() else { continue };
                    home.join(path)
                }
            };
            if let Ok(path) = path.canonicalize() {
                hosts.entry(path).or_insert_with(|| host.into());
            }
        }
    }
    hosts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_private_keys_with_host_names_and_ignores_non_keys() {
        let root = tempfile::tempdir().unwrap();
        let ssh = root.path().canonicalize().unwrap();
        let mut binary = b"openssh-key-v1\0".to_vec();
        binary.extend_from_slice(&10_u32.to_be_bytes());
        binary.extend_from_slice(b"aes256-ctr");
        fs::write(
            ssh.join("my key"),
            format!(
                "{OPENSSH_HEADER}\n{}\n-----END OPENSSH PRIVATE KEY-----\n",
                STANDARD.encode(binary)
            ),
        )
        .unwrap();
        for name in ["id_rsa", "ignored.pub", "known_hosts"] {
            fs::write(
                ssh.join(name),
                "-----BEGIN RSA PRIVATE KEY-----\nopaque body",
            )
            .unwrap();
        }
        fs::write(ssh.join("notes"), "not a key").unwrap();
        fs::write(ssh.join("config"), "Host *\n IdentityFile ~/.ssh/id_rsa\nHost github.com\n IdentityFile=\"~/.ssh/my key\"\n").unwrap();
        let keys = list(&ssh).unwrap();
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0].suggested_name, "ID_RSA_SSH_KEY");
        assert!(!keys[0].encrypted);
        assert_eq!(keys[1].suggested_name, "GITHUB_COM_SSH_KEY");
        assert!(keys[1].encrypted);
        assert!(!serde_json::to_string(&keys)
            .unwrap()
            .contains("PRIVATE KEY"));
    }
}
