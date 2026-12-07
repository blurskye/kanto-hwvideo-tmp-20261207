//! Derived semantic index backed by embedded Qdrant Edge.
use crate::credentials::store::CredentialStore;
pub use kanto_contracts::memory::VectorBackendStatus;
use serde::Deserialize;
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub struct VectorHit {
    pub memory_id: String,
    pub memory_version: u64,
}

pub fn backend_status(credential_store: &CredentialStore) -> anyhow::Result<VectorBackendStatus> {
    let kind = credential_store.effective_setting("KANTO_VECTOR_KIND", "edge")?;
    Ok(match kind.value.as_str() {
        "edge" => VectorBackendStatus {
            kind: "edge".into(),
            label: "Qdrant Edge".into(),
            configured: true,
            source: format!("{:?}", kind.source).to_ascii_lowercase(),
        },
        _ => anyhow::bail!(
            "Only local vector storage is supported. Set KANTO_VECTOR_KIND=edge; existing memory records and local indexes are preserved."
        ),
    })
}

pub fn upsert(
    credential_store: &CredentialStore,
    data_dir: &Path,
    descriptor: &str,
    dimensions: usize,
    memory_id: &str,
    version: u64,
    vector: Vec<f32>,
) -> anyhow::Result<()> {
    validate_vector(&vector, dimensions)?;
    backend_status(credential_store)?;
    with_edge_index(data_dir, descriptor, dimensions, |index| {
        index.upsert(memory_id, version, vector)
    })
}

/// Remove obsolete versions with one shard update and flush, including sparse histories.
pub fn delete_versions(
    credential_store: &CredentialStore,
    data_dir: &Path,
    descriptor: &str,
    dimensions: usize,
    memory_id: &str,
    versions: std::ops::RangeInclusive<u64>,
) -> anyhow::Result<()> {
    if versions.is_empty() {
        return Ok(());
    }
    backend_status(credential_store)?;
    with_edge_index(data_dir, descriptor, dimensions, |index| {
        index.delete_versions(memory_id, versions)
    })
}

pub(super) const MAX_SEARCH_HITS: usize = 100;

pub fn search(
    credential_store: &CredentialStore,
    data_dir: &Path,
    descriptor: &str,
    dimensions: usize,
    vector: Vec<f32>,
    limit: usize,
    eligible: Option<&[(String, u64)]>,
) -> anyhow::Result<Vec<VectorHit>> {
    validate_vector(&vector, dimensions)?;
    if !(1..=MAX_SEARCH_HITS).contains(&limit) {
        anyhow::bail!("Vector search limit must be between 1 and 100.")
    }
    backend_status(credential_store)?;
    if eligible.is_some_and(|versions| versions.is_empty()) {
        return Ok(Vec::new());
    }
    let filter = eligible.map(|versions| {
        qdrant_edge::Filter::default()
            .with_point_ids(versions.iter().map(|(id, version)| point_id(id, *version)))
    });
    with_edge_index(data_dir, descriptor, dimensions, |index| {
        index.search(vector, limit, filter, 0)
    })
}

pub(crate) fn index_root(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join("qdrant-edge")
}

fn with_edge_index<T>(
    data_dir: &Path,
    descriptor: &str,
    dimensions: usize,
    operation: impl FnOnce(&EdgeIndex) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex, OnceLock, Weak},
    };
    static LOCKS: OnceLock<Mutex<HashMap<(std::path::PathBuf, String), Weak<Mutex<()>>>>> =
        OnceLock::new();
    let root = data_dir.canonicalize()?;
    let descriptor = safe_component(descriptor)?;
    let key = (root.clone(), descriptor.to_owned());
    let lock = {
        let mut locks = LOCKS
            .get_or_init(Default::default)
            .lock()
            .map_err(|_| anyhow::anyhow!("Vector index registry lock is poisoned."))?;
        locks.retain(|_, lock| lock.strong_count() > 0);
        match locks.get(&key).and_then(Weak::upgrade) {
            Some(lock) => lock,
            None => {
                let lock = Arc::new(Mutex::new(()));
                locks.insert(key, Arc::downgrade(&lock));
                lock
            }
        }
    };
    // A weak index can expire before its destructor releases the shard and
    // file lock. Keep open, use and close under the same per-index mutex.
    let _guard = lock
        .lock()
        .map_err(|_| anyhow::anyhow!("Vector index operation lock is poisoned."))?;
    let path = index_root(&root).join(descriptor);
    let index = EdgeIndex::open(path, descriptor, dimensions)?;
    operation(&index)
}

struct EdgeIndex {
    shard: qdrant_edge::EdgeShard,
    descriptor: String,
    _lock: EdgeLock,
}

impl EdgeIndex {
    fn open(path: std::path::PathBuf, descriptor: &str, dimensions: usize) -> anyhow::Result<Self> {
        use qdrant_edge::{Distance, EdgeConfigBuilder, EdgeVectorParamsBuilder};
        std::fs::create_dir_all(&path)?;
        restrict_dir(&path)?;
        let process_lock = EdgeLock::acquire(path.join(".kanto.lock"))?;
        let shard = if path.join("edge_config.json").is_file() {
            qdrant_edge::EdgeShard::load(&path, None)?
        } else {
            let config = EdgeConfigBuilder::new()
                .on_disk_payload(true)
                .vector(
                    descriptor,
                    EdgeVectorParamsBuilder::new(dimensions, Distance::Cosine)
                        .on_disk(true)
                        .build(),
                )
                .build();
            qdrant_edge::EdgeShard::new(&path, config)?
        };
        Ok(Self {
            shard,
            descriptor: descriptor.into(),
            _lock: process_lock,
        })
    }

    fn upsert(&self, memory_id: &str, version: u64, vector: Vec<f32>) -> anyhow::Result<()> {
        use qdrant_edge::{
            external::serde_json::{Map, Value},
            PointInsertOperations, PointOperations, PointStructPersisted, UpdateOperation,
            VectorPersisted, VectorStructPersisted,
        };
        let mut payload = Map::new();
        payload.insert("memory_id".into(), Value::String(memory_id.into()));
        payload.insert("memory_version".into(), Value::String(version.to_string()));
        payload.insert("descriptor".into(), Value::String(self.descriptor.clone()));
        let point = PointStructPersisted {
            id: point_id(memory_id, version),
            vector: VectorStructPersisted::Named(std::collections::HashMap::from([(
                self.descriptor.clone(),
                VectorPersisted::Dense(vector),
            )])),
            payload: Some(qdrant_edge::Payload(payload)),
        };
        self.shard.update(UpdateOperation::PointOperation(
            PointOperations::UpsertPoints(PointInsertOperations::PointsList(vec![point])),
        ))?;
        // Flush before the job is acknowledged.
        self.shard.flush()?;
        Ok(())
    }

    fn delete_versions(
        &self,
        memory_id: &str,
        versions: std::ops::RangeInclusive<u64>,
    ) -> anyhow::Result<()> {
        use qdrant_edge::{
            Condition, FieldCondition, Filter, PointOperations, ScrollRequest, UpdateOperation,
        };
        let mut request = ScrollRequest::new();
        request.limit = Some(256);
        request.filter = Some(Filter::new_must(Condition::Field(
            FieldCondition::new_match(
                "memory_id".parse().expect("valid memory payload key"),
                memory_id.to_owned().into(),
            ),
        )));
        loop {
            let (points, next) = self.shard.scroll(request.clone())?;
            let ids = points
                .into_iter()
                .filter(|point| {
                    point
                        .payload
                        .as_ref()
                        .and_then(|payload| payload.0.get("memory_version"))
                        .and_then(|value| value.as_str())
                        .and_then(|value| value.parse::<u64>().ok())
                        .is_some_and(|version| versions.contains(&version))
                })
                .map(|point| point.id)
                .collect::<Vec<_>>();
            if !ids.is_empty() {
                self.shard.update(UpdateOperation::PointOperation(
                    PointOperations::DeletePoints { ids },
                ))?;
            }
            let Some(next) = next else { break };
            request.offset = Some(next);
        }
        self.shard.flush()?;
        Ok(())
    }

    fn search(
        &self,
        vector: Vec<f32>,
        limit: usize,
        filter: Option<qdrant_edge::Filter>,
        offset: usize,
    ) -> anyhow::Result<Vec<VectorHit>> {
        use qdrant_edge::{
            NamedQuery, QueryEnum, QueryRequest, ScoringQuery, WithPayloadInterface, WithVector,
        };
        let end = offset
            .checked_add(limit)
            .ok_or_else(|| anyhow::anyhow!("Vector search window is too large."))?;
        let request = QueryRequest {
            prefetches: Vec::new(),
            query: Some(ScoringQuery::Vector(QueryEnum::Nearest(NamedQuery {
                query: vector.into(),
                using: Some(self.descriptor.clone()),
            }))),
            filter,
            score_threshold: None,
            limit: end,
            offset: 0,
            params: None,
            with_vector: WithVector::Bool(false),
            with_payload: WithPayloadInterface::Bool(true),
        };
        self.shard
            .query(request)?
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|hit| decode_hit(hit, &self.descriptor))
            .collect()
    }
}

struct EdgeLock {
    file: std::fs::File,
}

impl EdgeLock {
    fn acquire(path: std::path::PathBuf) -> anyhow::Result<Self> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .open(&path)?;
        file.try_lock()
            .map_err(|error| anyhow::anyhow!("Qdrant Edge is already open: {error}"))?;
        restrict_file(&path)?;
        Ok(Self { file })
    }
}

impl Drop for EdgeLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

fn point_uuid(memory_id: &str, version: u64) -> uuid::Uuid {
    let value = format!("{memory_id}:{version}");
    uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_URL, value.as_bytes())
}

fn point_id(memory_id: &str, version: u64) -> qdrant_edge::PointId {
    qdrant_edge::PointId::Uuid(point_uuid(memory_id, version))
}

fn decode_hit(hit: qdrant_edge::ScoredPoint, descriptor: &str) -> anyhow::Result<VectorHit> {
    if !hit.score.is_finite() {
        anyhow::bail!("Qdrant Edge returned a non-finite score.")
    }
    let payload = hit
        .payload
        .ok_or_else(|| anyhow::anyhow!("Qdrant Edge hit has no payload."))?;
    #[derive(Deserialize)]
    struct Payload {
        memory_id: String,
        memory_version: String,
        descriptor: String,
    }
    let payload: Payload = serde_json::from_value(serde_json::Value::Object(payload.0))?;
    if payload.descriptor != descriptor {
        anyhow::bail!("Qdrant Edge payload belongs to a different embedding space.")
    }
    Ok(VectorHit {
        memory_id: payload.memory_id,
        memory_version: payload.memory_version.parse()?,
    })
}

fn validate_vector(vector: &[f32], dimensions: usize) -> anyhow::Result<()> {
    if dimensions == 0
        || vector.len() != dimensions
        || !vector.iter().all(|value| value.is_finite())
    {
        anyhow::bail!("Vector dimensions or values are invalid.")
    }
    Ok(())
}

fn safe_component(value: &str) -> anyhow::Result<&str> {
    if value.is_empty()
        || value.len() > 120
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        anyhow::bail!("Embedding descriptor id is unsafe for local storage.")
    }
    Ok(value)
}

#[cfg(unix)]
fn restrict_dir(path: &std::path::Path) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    Ok(())
}

#[cfg(not(unix))]
fn restrict_dir(_: &std::path::Path) -> anyhow::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn restrict_file(path: &std::path::Path) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}

#[cfg(not(unix))]
fn restrict_file(_: &std::path::Path) -> anyhow::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_identity_is_stable_across_retries() {
        assert_eq!(point_id("mem_a", 1), point_id("mem_a", 1));
        assert_ne!(point_id("mem_a", 1), point_id("mem_a", 2));
    }

    #[test]
    fn rejects_invalid_vectors() {
        assert!(validate_vector(&[0.1, 0.2], 2).is_ok());
        assert!(validate_vector(&[0.1], 2).is_err());
        assert!(validate_vector(&[f32::NAN], 1).is_err());
    }

    #[test]
    fn same_descriptor_does_not_share_vectors_between_runtime_roots() {
        let root =
            std::env::temp_dir().join(format!("kanto-vector-roots-{}", uuid::Uuid::new_v4()));
        let a = root.join("a");
        let b = root.join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        with_edge_index(&a, "isolation-fixture", 2, |first| {
            with_edge_index(&b, "isolation-fixture", 2, |second| {
                first.upsert("only-a", 1, vec![1.0, 0.0])?;
                assert_eq!(
                    first.search(vec![1.0, 0.0], 5, None, 0)?[0].memory_id,
                    "only-a"
                );
                assert!(second.search(vec![1.0, 0.0], 5, None, 0)?.is_empty());
                Ok(())
            })
        })
        .unwrap();
        let lock = EdgeLock::acquire(a.join("qdrant-edge/isolation-fixture/.kanto.lock")).unwrap();
        drop(lock);
        with_edge_index(&a, "isolation-fixture", 2, |reopened| {
            assert_eq!(
                reopened.search(vec![1.0, 0.0], 5, None, 0)?[0].memory_id,
                "only-a"
            );
            Ok(())
        })
        .unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn concurrent_operations_close_the_index_before_releasing_the_next_caller() {
        let root =
            std::env::temp_dir().join(format!("kanto-vector-close-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let start = std::sync::Barrier::new(4);
        std::thread::scope(|threads| {
            for worker in 0..4 {
                let root = &root;
                let start = &start;
                threads.spawn(move || {
                    start.wait();
                    for version in 1..=5 {
                        with_edge_index(root, "concurrent-fixture", 2, |index| {
                            index.upsert(&format!("memory-{worker}"), version, vec![1.0, 0.0])
                        })
                        .unwrap();
                    }
                });
            }
        });
        with_edge_index(&root, "concurrent-fixture", 2, |index| {
            let hits = index.search(vec![1.0, 0.0], 100, None, 0)?;
            assert_eq!(hits.len(), 20);
            for worker in 0..4 {
                for version in 1..=5 {
                    assert!(hits.contains(&VectorHit {
                        memory_id: format!("memory-{worker}"),
                        memory_version: version
                    }));
                }
            }
            Ok(())
        })
        .unwrap();
        let failed: anyhow::Result<()> = with_edge_index(&root, "concurrent-fixture", 2, |_| {
            anyhow::bail!("Operation failed")
        });
        assert!(failed.is_err());
        let lock =
            EdgeLock::acquire(root.join("qdrant-edge/concurrent-fixture/.kanto.lock")).unwrap();
        drop(lock);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn batch_deletion_preserves_current_and_other_memories() {
        let root =
            std::env::temp_dir().join(format!("kanto-vector-delete-{}", uuid::Uuid::new_v4()));
        let index = EdgeIndex::open(root.clone(), "batch-test", 2).unwrap();
        for version in [1, 50, 100] {
            index.upsert("memory", version, vec![1.0, 0.0]).unwrap();
        }
        index.upsert("other", 1, vec![1.0, 0.0]).unwrap();
        index.upsert("memory", u64::MAX, vec![1.0, 0.0]).unwrap();
        index.delete_versions("memory", 101..=u64::MAX).unwrap();
        index.delete_versions("memory", 1..=99).unwrap();
        let hits = index.search(vec![1.0, 0.0], 5, None, 0).unwrap();
        assert_eq!(hits.len(), 2);
        assert!(hits.contains(&VectorHit {
            memory_id: "memory".into(),
            memory_version: 100
        }));
        assert!(hits.contains(&VectorHit {
            memory_id: "other".into(),
            memory_version: 1
        }));
        drop(index);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn semantic_pages_are_disjoint_and_stop_at_the_end_of_the_index() {
        let path = crate::storage::db::test_support::TestDirectory::new();
        let index = EdgeIndex::open(path.to_path_buf(), "page-test", 2).unwrap();
        for (id, vector) in [
            ("other-project", vec![1.0, 0.0]),
            ("other-folder", vec![0.9, 0.1]),
            ("visible", vec![0.5, 0.5]),
        ] {
            index.upsert(id, 1, vector).unwrap();
        }

        let page = |offset| index.search(vec![1.0, 0.0], 2, None, offset).unwrap();
        let first = page(0);
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].memory_id, "other-project");
        assert_eq!(first[1].memory_id, "other-folder");
        let next = page(2);
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].memory_id, "visible");
        assert!(page(3).is_empty());
    }

    #[test]
    fn qdrant_edge_round_trips_memory_vectors() {
        let path = std::env::temp_dir().join(format!(
            "kanto-qdrant-edge-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let index = EdgeIndex::open(path.clone(), "test-space", 2).unwrap();
        index.upsert("mem_test", 1, vec![1.0, 0.0]).unwrap();
        let hits = index.search(vec![1.0, 0.0], 5, None, 0).unwrap();
        assert_eq!(hits[0].memory_id, "mem_test");
        index.delete_versions("mem_test", 1..=1).unwrap();
        assert!(index.search(vec![1.0, 0.0], 5, None, 0).unwrap().is_empty());
        drop(index);
        let _ = std::fs::remove_dir_all(path);
    }
}
