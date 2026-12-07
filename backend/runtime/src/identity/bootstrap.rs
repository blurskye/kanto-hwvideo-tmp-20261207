//! First-owner proof, distinct from login and invitations for existing users.

use super::{secrets_match, IdentityService};
use base64::Engine;
use rand::{rngs::SysRng, TryRng};
#[cfg(unix)]
use std::io::Write;
use std::{io::Read, path::Path};

#[derive(Debug)]
pub struct SetupCodeRejected;

impl std::fmt::Display for SetupCodeRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Initialization token is invalid.")
    }
}

impl std::error::Error for SetupCodeRejected {}

fn read_initialization_token(path: &Path) -> anyhow::Result<String> {
    #[cfg(unix)]
    let file = {
        use rustix::fs::{open, Mode, OFlags};
        use std::os::unix::fs::PermissionsExt;
        let file = std::fs::File::from(open(
            path,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )?);
        let metadata = file.metadata()?;
        anyhow::ensure!(
            metadata.is_file() && metadata.permissions().mode() & 0o077 == 0,
            "Initialization token must be a private regular file (mode 0600)."
        );
        file
    };
    // Owner-only, singly linked and not behind a reparse point.
    #[cfg(windows)]
    let file = kanto_platform::private_file::open_private(path)?;
    #[cfg(not(any(unix, windows)))]
    let file = std::fs::File::open(path)?;
    let mut token = String::new();
    file.take(1025).read_to_string(&mut token)?;
    let valid = token.trim().strip_prefix("kinit_").is_some_and(|encoded| {
        encoded.len() == 43
            && base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(encoded)
                .is_ok_and(|bytes| bytes.len() == 32)
    });
    anyhow::ensure!(valid, "Initialization token is incomplete or invalid; remove initialization-token from the private data directory and restart setup.");
    Ok(token)
}

impl IdentityService {
    pub fn ensure_initialization_token(&self, data_dir: &Path) -> anyhow::Result<()> {
        #[cfg(windows)]
        {
            use kanto_platform::private_file;
            match private_file::check_directory(data_dir) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    if let Some(parent) = data_dir.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    private_file::create_private_directory(data_dir)?;
                }
                Err(error) => return Err(error.into()),
            }
            let path = data_dir.join("initialization-token");
            let mut bytes = [0; 32];
            SysRng.try_fill_bytes(&mut bytes)?;
            let token = format!(
                "kinit_{}\n",
                base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
            );
            // Published whole; another caller's valid proof is never replaced.
            match private_file::create_private(&path, token.as_bytes()) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
            read_initialization_token(&path).map(|_| ())
        }
        #[cfg(not(any(unix, windows)))]
        anyhow::bail!(
            "Protected initialization-token storage requires a supported native platform adapter."
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(data_dir)?;
            let metadata = std::fs::symlink_metadata(data_dir)?;
            anyhow::ensure!(
                metadata.is_dir()
                    && !metadata.file_type().is_symlink()
                    && metadata.permissions().mode() & 0o077 == 0,
                "Initialization directory must be a private directory (mode 0700)."
            );
            let path = data_dir.join("initialization-token");
            match std::fs::symlink_metadata(&path) {
                Ok(_) => return read_initialization_token(&path).map(|_| ()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
            let mut bytes = [0; 32];
            SysRng.try_fill_bytes(&mut bytes)?;
            let temporary = data_dir.join(format!(
                ".initialization-token-{}.tmp",
                uuid::Uuid::new_v4()
            ));
            let written = (|| -> anyhow::Result<()> {
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&temporary)?;
                writeln!(
                    file,
                    "kinit_{}",
                    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
                )?;
                file.sync_all()?;
                // Publish the complete file without replacing another caller's valid proof.
                match std::fs::hard_link(&temporary, &path) {
                    Ok(()) => std::fs::File::open(data_dir)?.sync_all()?,
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error.into()),
                }
                read_initialization_token(&path)?;
                Ok(())
            })();
            let _ = std::fs::remove_file(temporary);
            written
        }
    }

    pub async fn initialize(
        &self,
        data_dir: &Path,
        token: &str,
        username: &str,
        password: &str,
        now: i64,
    ) -> anyhow::Result<String> {
        anyhow::ensure!(
            !self.owner_configured().await?,
            "Runtime is already initialized."
        );
        let username = super::setup_username(username)?;
        anyhow::ensure!(token.len() <= 1024, SetupCodeRejected);
        self.ensure_initialization_token(data_dir)?;
        let path = data_dir.join("initialization-token");
        let expected = read_initialization_token(&path)?;
        anyhow::ensure!(
            !expected.trim().is_empty()
                && expected.len() <= 1024
                && secrets_match(token.trim(), expected.trim()),
            SetupCodeRejected
        );
        let password_hash = self.hash_password(password).await?;
        let mut bytes = [0; 16];
        SysRng.try_fill_bytes(&mut bytes)?;
        let user = format!(
            "usr_{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
        );
        self.create_initial_admin(&user, username, &password_hash, now)
            .await?;
        // The SQL claim is authoritative and single-use even if filesystem cleanup fails.
        if std::fs::remove_file(path).is_err() {
            eprintln!("Owner initialized; remove the obsolete initialization-token file from the private data directory.");
        }
        Ok(user)
    }

    /// First owner for this machine's own user, created over the private socket
    /// without a password. The single-use owner claim decides concurrent callers.
    pub async fn initialize_local_owner(
        &self,
        data_dir: &Path,
        username: &str,
        now: i64,
    ) -> anyhow::Result<String> {
        anyhow::ensure!(
            !self.owner_configured().await?,
            "Runtime is already initialized."
        );
        let username = super::setup_username(username)?;
        let mut bytes = [0; 16];
        SysRng.try_fill_bytes(&mut bytes)?;
        let user = format!(
            "usr_{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
        );
        self.create_local_owner(&user, username, now).await?;
        // The first-owner proof has no purpose once an owner exists.
        match std::fs::remove_file(data_dir.join("initialization-token")) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => eprintln!("Owner initialized; remove the obsolete initialization-token file from the private data directory."),
        }
        Ok(user)
    }
}
