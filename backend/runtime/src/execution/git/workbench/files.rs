//! Reads saved-file bytes and HEAD trees for the repository snapshot. Editor buffers are never read.

use super::*;

impl<'a, A, F> Workbench<'a, A>
where
    A: Fn() -> F + Send + Sync + 'static,
    F: Future<Output = Result<()>> + Send,
{
    pub(super) async fn tree(&self, commit: &str) -> Result<Vec<GitEntry>> {
        valid_oid(commit)?;
        parse_tree(
            &self
                .git(&[
                    "ls-tree".into(),
                    "-rz".into(),
                    "--full-tree".into(),
                    commit.into(),
                ])
                .await?,
        )
    }
    pub(super) async fn require_commit(&self, id: &str) -> Result<()> {
        valid_oid(id)?;
        ensure!(
            self.fixed(&["cat-file", "-t", id]).await? == "commit\n",
            "Object is not a locally available commit; no implicit fetch."
        );
        Ok(())
    }
    pub(super) fn open_file(&self, path: &str) -> Result<Option<File>> {
        open_file(&self.lease, path)
    }
}

fn open_file(lease: &File, path: &str) -> Result<Option<File>> {
    use rustix::fs::{openat, Mode, OFlags};
    let parts = Directory::parts(path)?;
    let (name, parents) = parts.split_last().context("Choose a file")?;
    let opened = (|| -> Result<File> {
        let mut parent = lease.try_clone()?;
        for part in parents {
            parent = File::from(openat(
                &parent,
                *part,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )?);
        }
        let file = File::from(openat(
            &parent,
            *name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )?);
        ensure!(
            file.metadata()?.is_file(),
            "Only regular files are supported."
        );
        Ok(file)
    })();
    match opened {
        Ok(file) => Ok(Some(file)),
        Err(error)
            if error.downcast_ref::<rustix::io::Errno>() == Some(&rustix::io::Errno::NOENT) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

pub(super) fn saved_bytes(lease: &File, path: &str) -> Result<Option<(String, Vec<u8>)>> {
    valid_path(path)?;
    let Some(file) = open_file(lease, path)? else {
        return Ok(None);
    };
    let meta = file.metadata()?;
    ensure!(
        meta.len() <= FILE_LIMIT as u64,
        "Saved file exceeds the exact inspection bound."
    );
    let mode = if meta.permissions().mode() & 0o111 != 0 {
        "100755"
    } else {
        "100644"
    };
    let mut bytes = Vec::new();
    file.take(FILE_LIMIT as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= FILE_LIMIT,
        "Saved file grew beyond the exact inspection bound."
    );
    Ok(Some((mode.into(), bytes)))
}

pub(super) fn working_entry(lease: &File, path: String) -> GitWorkingEntry {
    match saved_bytes(lease, &path) {
        Ok(Some((mode, bytes))) => GitWorkingEntry {
            path,
            mode: Some(mode),
            sha256: Some(hash(&bytes)),
            bytes: Some(bytes.len() as u64),
            unavailable: None,
        },
        Ok(None) => GitWorkingEntry {
            path,
            mode: None,
            sha256: None,
            bytes: None,
            unavailable: None,
        },
        Err(_) => GitWorkingEntry {
            path,
            mode: None,
            sha256: None,
            bytes: None,
            unavailable: Some(
                "Saved bytes unavailable: unsafe/symlink/submodule, unreadable or over 128 KiB."
                    .into(),
            ),
        },
    }
}

pub(super) fn hash(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(bytes))
}
pub(super) fn parse_tree(output: &str) -> Result<Vec<GitEntry>> {
    let mut entries = Vec::new();
    for record in output.split_terminator('\0') {
        let (meta, path) = record.split_once('\t').context("Invalid Git tree output")?;
        valid_path(path)?;
        let fields: Vec<_> = meta.split(' ').collect();
        ensure!(fields.len() == 3, "Invalid Git tree entry.");
        valid_oid(fields[2])?;
        entries.push(GitEntry {
            path: path.into(),
            mode: fields[0].into(),
            object_id: fields[2].into(),
            stage: 0,
        });
    }
    ensure!(
        entries.len() <= TREE_LIMIT,
        "Git tree exceeds exact inspection bound; no partial tree returned."
    );
    Ok(entries)
}
