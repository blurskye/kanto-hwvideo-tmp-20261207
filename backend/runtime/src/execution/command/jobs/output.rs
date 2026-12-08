//! Bounded, interleaved command output and one-second monitor batches.
use super::*;
use kanto_contracts::tools::project::JobNotify;
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags};
use std::{
    fs::File,
    io::{self, SeekFrom},
    os::unix::fs::MetadataExt,
    time::Instant,
};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
const KEEP: usize = 4 * 1024 * 1024;
const LIMIT: usize = 8 * 1024 * 1024;
const READ: usize = 64 * 1024;

#[cfg(test)]
mod tests;

const LOG_DIRECTORY: &str = "background-jobs";

fn log_name(id: &str) -> Result<String> {
    ensure!(
        id.strip_prefix("job-").is_some_and(|digits| {
            digits.len() == 32
                && digits
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        }),
        "Invalid background command ID"
    );
    Ok(format!("{id}.log"))
}

pub(super) struct LogDirectory(File);

impl LogDirectory {
    pub(super) fn open(data_dir: &Path) -> io::Result<Self> {
        Self::open_at(&File::open(data_dir)?)
    }

    fn open_at(root: &File) -> io::Result<Self> {
        let directory = fs::openat(
            root,
            LOG_DIRECTORY,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        Ok(Self(directory.into()))
    }

    pub(super) fn create(data_dir: &Path) -> io::Result<Self> {
        let root = File::open(data_dir)?;
        match fs::mkdirat(&root, LOG_DIRECTORY, Mode::from_raw_mode(0o700)) {
            Ok(()) | Err(rustix::io::Errno::EXIST) => Self::open_at(&root),
            Err(error) => Err(error.into()),
        }
    }

    fn open_file(&self, id: &str, flags: OFlags) -> Result<tokio::fs::File> {
        let file = File::from(fs::openat(
            &self.0,
            log_name(id)?.as_str(),
            flags | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        )?);
        let metadata = file.metadata()?;
        ensure!(
            metadata.is_file() && metadata.nlink() == 1,
            "Background command log is not a private regular file"
        );
        Ok(tokio::fs::File::from_std(file))
    }

    pub(super) fn remove(&self, id: &str) -> Result<()> {
        let name = log_name(id)?;
        let stat = match fs::statat(&self.0, name.as_str(), AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(rustix::io::Errno::NOENT) => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        ensure!(
            FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile && stat.st_nlink == 1,
            "Background command log is not a private regular file"
        );
        // unlinkat cannot follow a symlink even if the entry changes after stat.
        match fs::unlinkat(&self.0, name.as_str(), AtFlags::empty()) {
            Ok(()) | Err(rustix::io::Errno::NOENT) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    pub(super) fn remove_orphans(
        &self,
        retained: &std::collections::HashSet<String>,
    ) -> Result<()> {
        for entry in fs::Dir::read_from(&self.0)? {
            let entry = entry?;
            let Ok(name) = entry.file_name().to_str() else {
                continue;
            };
            let Some(id) = name.strip_suffix(".log") else {
                continue;
            };
            if log_name(id).is_ok() && !retained.contains(id) {
                if let Err(error) = self.remove(id) {
                    tracing::warn!(%error, "Could not remove orphan command log");
                }
            }
        }
        Ok(())
    }
}

pub(crate) struct Output {
    pub(super) database: Database,
    job: BackgroundJob,
    pub(super) directory: LogDirectory,
    pub(super) lock: tokio::sync::Mutex<()>,
    lines: Mutex<Lines>,
    pub(super) changed: tokio::sync::Notify,
}
struct Lines {
    window: Instant,
    sent: usize,
    pending: Vec<String>,
    skipped: usize,
}
impl Output {
    pub(super) fn create(
        database: Database,
        job: BackgroundJob,
        directory: LogDirectory,
    ) -> Result<Arc<Self>> {
        directory.open_file(&job.id, OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL)?;
        Ok(Arc::new(Self {
            database,
            job,
            directory,
            lock: Default::default(),
            changed: Default::default(),
            lines: Mutex::new(Lines {
                window: Instant::now(),
                sent: 0,
                pending: Vec::new(),
                skipped: 0,
            }),
        }))
    }
    pub(crate) fn reports_lines(&self) -> bool {
        self.job.notify == JobNotify::Lines
    }

    pub(crate) async fn append(&self, bytes: &[u8], previews: Vec<String>) -> Result<()> {
        let _lock = self.lock.lock().await;
        let mut file = self.directory.open_file(&self.job.id, OFlags::RDWR)?;
        let size = file.seek(SeekFrom::End(0)).await?;
        let size = size
            .checked_add(u64::try_from(bytes.len())?)
            .ok_or_else(|| anyhow::anyhow!("Command output size is out of range"))?;
        let rotation_origin = if size > LIMIT as u64 {
            let stored = queries::get(&self.database, self.job.chat_id, &self.job.id).await?;
            Some(output_end(stored.output_start, size)? - KEEP as i64)
        } else {
            None
        };
        file.write_all(bytes).await?;
        file.flush().await?;
        if let Some(origin) = rotation_origin {
            // Retain the old bytes until the new logical origin has been saved.
            // A transient database error must not pair a truncated log with its old cursor.
            file.seek(SeekFrom::Start(0)).await?;
            let mut original = Vec::new();
            (&mut file).take(size).read_to_end(&mut original).await?;
            ensure!(
                original.len() as u64 == size,
                "Command log changed during rotation"
            );
            let rotated = async {
                file.seek(SeekFrom::Start(0)).await?;
                file.write_all(&original[original.len() - KEEP..]).await?;
                file.set_len(KEEP as u64).await?;
                file.flush().await?;
                queries::set_output_start(&self.database, &self.job.id, origin).await
            }
            .await;
            if let Err(error) = rotated {
                file.seek(SeekFrom::Start(0)).await?;
                file.write_all(&original).await?;
                file.set_len(size).await?;
                file.flush().await?;
                return Err(error);
            }
        }
        if !previews.is_empty() && self.reports_lines() {
            let mut lines = self
                .lines
                .lock()
                .map_err(|_| anyhow::anyhow!("Command monitor unavailable"))?;
            for line in previews {
                if lines.sent + lines.pending.len() < 200 {
                    lines.pending.push(line);
                } else {
                    lines.skipped += 1;
                }
            }
        }
        self.changed.notify_waiters();
        Ok(())
    }
    pub(super) async fn report_lines(&self, final_batch: bool) -> Result<()> {
        // Only the job owner reports. Appenders may add lines while publication waits,
        // but confirmed batches alone are removed from the front of the queue.
        loop {
            let batch: Vec<String> = self
                .lines
                .lock()
                .map_err(|_| anyhow::anyhow!("Command monitor unavailable"))?
                .pending
                .iter()
                .take(50)
                .cloned()
                .collect();
            if batch.is_empty() {
                break;
            }
            let message = format!(
                "Background command {} output:\n{}",
                self.job.id,
                batch.join("\n")
            );
            queries::publish(&self.database, &self.job.id, &message).await?;
            let mut lines = self
                .lines
                .lock()
                .map_err(|_| anyhow::anyhow!("Command monitor unavailable"))?;
            lines.pending.drain(..batch.len());
            lines.sent += batch.len();
        }
        let reset = {
            let lines = self
                .lines
                .lock()
                .map_err(|_| anyhow::anyhow!("Command monitor unavailable"))?;
            (final_batch || lines.window.elapsed() >= Duration::from_secs(60))
                .then_some(lines.skipped)
        };
        if let Some(skipped) = reset {
            if skipped > 0 {
                let message = format!(
                    "Background command {}: {} more lines; read them with command_output",
                    self.job.id, skipped
                );
                queries::publish(&self.database, &self.job.id, &message).await?;
            }
            let mut lines = self
                .lines
                .lock()
                .map_err(|_| anyhow::anyhow!("Command monitor unavailable"))?;
            lines.window = Instant::now();
            lines.sent = 0;
            lines.skipped -= skipped;
        }
        Ok(())
    }
    pub(super) async fn tail(&self) -> Result<String> {
        let _lock = self.lock.lock().await;
        tail_file(&self.directory, &self.job.id).await
    }
}
pub(super) async fn tail_file(directory: &LogDirectory, id: &str) -> Result<String> {
    let mut file = directory.open_file(id, OFlags::RDONLY)?;
    let len = file.metadata().await?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(READ as u64)))
        .await?;
    let mut bytes = Vec::new();
    file.take(READ as u64).read_to_end(&mut bytes).await?;
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<_> = text.lines().collect();
    Ok(lines[lines.len().saturating_sub(40)..].join("\n"))
}
fn output_end(origin: i64, len: u64) -> Result<i64> {
    ensure!(origin >= 0, "Command output origin must be nonnegative");
    origin
        .checked_add(i64::try_from(len)?)
        .ok_or_else(|| anyhow::anyhow!("Command output offset is out of range"))
}

pub(super) async fn read_file(
    directory: &LogDirectory,
    stored: &queries::StoredJob,
    offset: Option<i64>,
) -> Result<(Vec<u8>, i64)> {
    let mut file = directory.open_file(&stored.job.id, OFlags::RDONLY)?;
    let end = output_end(stored.output_start, file.metadata().await?.len())?;
    let requested = offset.unwrap_or(stored.output_start);
    let start = requested
        .max(stored.output_start)
        .max(end - READ as i64)
        .min(end);
    let skipped = start.saturating_sub(requested);
    file.seek(SeekFrom::Start((start - stored.output_start) as u64))
        .await?;
    let mut bytes = Vec::new();
    file.take(READ as u64).read_to_end(&mut bytes).await?;
    let complete = super::super::complete_utf8_len(&bytes);
    let end = output_end(start, complete as u64)?;
    bytes.truncate(complete);
    if skipped > 0 {
        let mut shown =
            format!("[Skipped {skipped} bytes of command output before this tail.]\n").into_bytes();
        shown.extend(bytes);
        bytes = shown;
    }
    Ok((bytes, end))
}
