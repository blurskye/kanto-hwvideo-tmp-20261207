//! Verified, disk-backed read windows. Cache capacity limits open resources,
//! never the number or size of attachments a user may store or send.
use super::*;
use anyhow::{anyhow, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    fs::File,
    io::{BufRead, BufReader, Cursor, Read, Seek, Write},
    sync::Mutex,
};
use tokio::sync::watch;

// Chunk RPCs do not share a download lifetime, so keep a bounded number of
// decoded descriptors across requests, even when a single file is large.
const CACHE_FILES: usize = 4;

pub(in crate::attachments) fn compressed_bound(size: u64) -> anyhow::Result<u64> {
    size.checked_add(size / 64)
        .and_then(|n| n.checked_add(65536))
        .ok_or_else(|| anyhow!("Invalid attachment size."))
}

#[derive(Eq, Hash, PartialEq)]
struct Key {
    object_key: Option<String>,
    sha256: String,
    size: u64,
    version: Version,
}

#[derive(Eq, Hash, PartialEq)]
enum Version {
    File {
        device: u64,
        inode: u64,
        changed: i64,
        changed_ns: i64,
        length: u64,
    },
    Inline([u8; 32]),
}

enum Compressed {
    File(File),
    Inline(Vec<u8>),
}

type Decoded = Result<Arc<File>, String>;

#[derive(Default)]
struct Cache {
    files: VecDeque<(Arc<Key>, Arc<File>)>,
    decoding: HashMap<Arc<Key>, watch::Receiver<Option<Decoded>>>,
}

#[derive(Default)]
pub(super) struct Payloads {
    cache: Mutex<Cache>,
}

impl Payloads {
    pub(super) async fn get(
        self: &Arc<Self>,
        store: &BlobStore,
        data_dir: &Path,
        object_key: Option<String>,
        inline: Vec<u8>,
        sha256: &str,
        size: u64,
        permit: tokio::sync::SemaphorePermit<'static>,
    ) -> anyhow::Result<Arc<File>> {
        validate_sha256(sha256)?;
        ensure!(i64::try_from(size).is_ok(), "Invalid attachment metadata.");
        let bound = compressed_bound(size)?;
        // Revalidate the backing bytes even on a cache hit. A replacement or
        // poisoned inline row must not be hidden by a previously valid copy.
        let (compressed, version, permit) = if let Some(key) = &object_key {
            store.resolve_key(key)?;
            let root = store.directory.clone();
            let key = key.clone();
            let (compressed, version, permit) = tokio::task::spawn_blocking(move || {
                let file = files::open(&root, &key)?;
                let m = file.metadata()?;
                ensure!(
                    m.len() <= bound,
                    "Compressed attachment exceeds its metadata."
                );
                let version = file_version(&file, &m)?;
                Ok::<_, anyhow::Error>((Compressed::File(file), version, permit))
            })
            .await??;
            (compressed, version, permit)
        } else {
            ensure!(
                inline.len() as u64 <= bound,
                "Compressed attachment exceeds its metadata."
            );
            tokio::task::spawn_blocking(move || {
                let version = Version::Inline(Sha256::digest(&inline).into());
                (Compressed::Inline(inline), version, permit)
            })
            .await?
        };
        let key = Arc::new(Key {
            object_key,
            sha256: sha256.to_owned(),
            size,
            version,
        });
        let mut result = {
            let mut cache = self.cache.lock().expect("payload cache");
            if let Some(index) = cache.files.iter().position(|(k, _)| k == &key) {
                let entry = cache.files.remove(index).expect("located entry");
                let file = entry.1.clone();
                cache.files.push_back(entry);
                return Ok(file);
            }
            if let Some(pending) = cache.decoding.get(&key) {
                pending.clone()
            } else {
                let (sender, receiver) = watch::channel(None);
                cache.decoding.insert(key.clone(), receiver.clone());
                let payloads = self.clone();
                let directory = data_dir.join("attachment-staging");
                let identity = key.clone();
                let decode = tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    decode(compressed, &directory, &identity)
                });
                // Finish for the other readers even if the first caller leaves.
                tokio::spawn(async move {
                    let result = match decode.await {
                        Ok(Ok(file)) => Ok(file),
                        Ok(Err(error)) => Err(format!("{error:#}")),
                        Err(error) => Err(format!("Attachment decode stopped: {error}")),
                    };
                    let mut cache = payloads.cache.lock().expect("payload cache");
                    if let Ok(file) = &result {
                        if cache.files.len() == CACHE_FILES {
                            cache.files.pop_front();
                        }
                        cache.files.push_back((key.clone(), file.clone()));
                    }
                    sender.send_replace(Some(result));
                    cache.decoding.remove(&key);
                });
                receiver
            }
        };
        let result = result
            .wait_for(Option::is_some)
            .await
            .map_err(|_| anyhow!("Attachment decode stopped."))?;
        result
            .as_ref()
            .expect("completed decode")
            .clone()
            .map_err(anyhow::Error::msg)
    }
}

#[cfg(unix)]
fn file_version(_: &File, m: &std::fs::Metadata) -> anyhow::Result<Version> {
    use std::os::unix::fs::MetadataExt;
    Ok(Version::File {
        device: m.dev(),
        inode: m.ino(),
        changed: m.ctime(),
        changed_ns: m.ctime_nsec(),
        length: m.len(),
    })
}

/// Windows has no inode change time here; stored objects are never written in
/// place, so the last write time and length stand in for it.
#[cfg(windows)]
fn file_version(file: &File, m: &std::fs::Metadata) -> anyhow::Result<Version> {
    use std::os::windows::fs::MetadataExt;
    let identity = kanto_platform::private_file::file_identity(file)?;
    Ok(Version::File {
        device: identity.volume,
        inode: identity.index,
        changed: m.last_write_time() as i64,
        changed_ns: 0,
        length: m.len(),
    })
}

fn decode(compressed: Compressed, directory: &Path, key: &Key) -> anyhow::Result<Arc<File>> {
    let input: Box<dyn BufRead> = match compressed {
        Compressed::File(file) => Box::new(BufReader::new(file)),
        Compressed::Inline(bytes) => Box::new(Cursor::new(bytes)),
    };
    let mut decoder = zstd::stream::read::Decoder::with_buffer(input)?;
    decoder.window_log_max(25)?; // Decoder working memory, not file size.
    let mut output = files::temporary(directory)?;
    let mut hash = Sha256::new();
    let mut total = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let n = decoder.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        total = total
            .checked_add(n as u64)
            .ok_or_else(|| anyhow!("Invalid payload."))?;
        ensure!(
            total <= key.size,
            "Attachment payload exceeds its metadata."
        );
        hash.update(&buffer[..n]);
        output.write_all(&buffer[..n])?;
    }
    ensure!(
        total == key.size && data_encoding::HEXLOWER.encode(&hash.finalize()) == key.sha256,
        "Attachment payload integrity check failed."
    );
    output.rewind()?;
    Ok(Arc::new(output))
}
