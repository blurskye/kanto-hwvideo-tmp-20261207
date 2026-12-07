//! Reads exact Git snapshots and dispatches state-guarded repository queries.

use super::*;

pub async fn query<A, F>(
    resources: &RuntimeResources,
    runtime: &str,
    principal: &Principal,
    request: GitQueryRequest,
    authority: A,
) -> Result<GitQueryResult>
where
    A: Fn() -> F + Send + Sync + 'static,
    F: Future<Output = Result<()>> + Send,
{
    if let GitQuery::Operations(query) = &request.query {
        ensure!(
            request.expected_state.is_none(),
            "Operations history does not use a repository snapshot guard."
        );
        return operations::query(
            resources,
            runtime,
            principal,
            request.scope,
            query.clone(),
            authority,
        )
        .await;
    }
    if request.query == GitQuery::Checkout {
        ensure!(
            request.expected_state.is_none(),
            "Checkout names do not use a repository snapshot guard."
        );
        let scope = request.scope;
        return match Workbench::open_checkout(
            resources,
            runtime,
            principal,
            scope.clone(),
            authority,
        )
        .await
        {
            Ok(bench) => Ok(GitQueryResult::Checkout {
                checkouts: bench.checkouts(false).await?,
                scope,
            }),
            Err(error) if error.is::<NotARepository>() => {
                Ok(GitQueryResult::NoRepository { scope })
            }
            Err(error) => Err(error),
        };
    }
    let context = request.query == GitQuery::Context;
    if context {
        ensure!(
            request.expected_state.is_none(),
            "Context is an independent identity read, not a file-state guarded query."
        );
    }
    let bench = match Workbench::open_read(
        resources,
        runtime,
        principal,
        request.scope.clone(),
        authority,
    )
    .await
    {
        Err(error) if context && error.is::<NotARepository>() => {
            return Ok(GitQueryResult::NoRepository {
                scope: request.scope,
            });
        }
        result => result?,
    };
    if context {
        return Ok(GitQueryResult::Context(bench.repository_context().await?));
    }
    bench.require_supported_git()?;
    if let GitQuery::Graph { cursor, limit } = &request.query {
        ensure!(
            request.expected_state.is_none(),
            "Graph uses its typed history cursor guard, not a file/mutation snapshot guard."
        );
        return Ok(GitQueryResult::Graph(
            bench.graph(cursor.as_ref(), *limit).await?,
        ));
    }
    if request.query == GitQuery::Refs {
        ensure!(
            request.expected_state.is_none(),
            "Refs is an independent metadata read, not a file-state guarded query."
        );
        return Ok(GitQueryResult::Refs(bench.guarded_refs().await?));
    }
    if request.query == GitQuery::Worktrees {
        ensure!(
            request.expected_state.is_none(),
            "Worktrees is an independent metadata read, not a file-state guarded query."
        );
        return Ok(GitQueryResult::Worktrees {
            scope: request.scope,
            worktrees: bench.worktrees().await?,
        });
    }
    // Snapshot is the only remaining query, and it is guarded by the repository state.
    let GitQuery::Snapshot = request.query else {
        unreachable!("Independent reads are dispatched above")
    };
    let before = bench.snapshot().await?;
    if let Some(expected) = request.expected_state {
        ensure!(
            expected == before.state,
            "Git state changed; request a fresh snapshot."
        );
    }
    bench.authorize().await?;
    Ok(GitQueryResult::Snapshot(before))
}

impl<'a, A, F> Workbench<'a, A>
where
    A: Fn() -> F + Send + Sync + 'static,
    F: Future<Output = Result<()>> + Send,
{
    /// The repository's worktrees, from `git worktree list --porcelain -z`. The main one comes first.
    pub(super) async fn worktrees(&self) -> Result<Vec<GitWorktree>> {
        let mut worktrees = parse_worktrees(
            &self
                .fixed(&["worktree", "list", "--porcelain", "-z"])
                .await?,
        )?;
        // Do not use arbitrary registry paths as working directories. Only the
        // descriptor-verified checkout read can attach a count.
        if let Ok(checkouts) = self.checkouts(true).await {
            for row in &mut worktrees {
                row.changed_files = checkouts
                    .iter()
                    .find(|item| item.path == row.path)
                    .and_then(|item| item.changed_files);
            }
        }
        self.authorize().await?;
        Ok(worktrees)
    }
    pub(super) async fn refs(&self) -> Result<Vec<GitRef>> {
        parse_refs(
            &self
                .fixed(&[
                    "for-each-ref",
                    "--format=%(refname)%09%(objectname)%09%(*objectname)%09%(upstream)",
                ])
                .await?,
        )
    }
    pub(super) async fn snapshot(&self) -> Result<GitSnapshot> {
        self.authorize().await?;
        self.require_snapshot_layout().await?;
        self.metadata_safety().await?;
        let context_guard = self.context_guard_bytes()?;
        let guarded_paths = [
            "index",
            "config",
            "HEAD",
            "packed-refs",
            "shallow",
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
        ];
        let guarded_before = guarded_paths
            .iter()
            .map(|path| self.metadata_bytes(path))
            .collect::<Result<Vec<_>>>()?;
        let head_text = String::from_utf8(
            self.metadata_bytes("HEAD")?
                .context("Git HEAD unavailable")?,
        )?;
        let head_text = head_text.trim();
        let refs = self.refs().await?;
        let (head_ref, head) = history::resolve_history_head(
            head_text,
            &refs,
            self.metadata_bytes("packed-refs")?.as_deref(),
        )?;
        if let Some(name) = head_ref.as_deref().filter(|_| head.is_none()) {
            ensure!(
                self.metadata_file(name)?.is_none(),
                "HEAD refers to an unavailable/broken ref, not an unborn branch."
            );
        }
        let head_tree = match &head {
            Some(id) => {
                self.require_commit(id).await?;
                self.tree(id).await?
            }
            None => Vec::new(),
        };
        let index = parse_index(
            &self
                .fixed(&["ls-files", "--stage", "--debug", "-z"])
                .await?,
        )?;
        let untracked = self
            .fixed(&[
                "ls-files",
                "--others",
                "--cached",
                "--exclude-standard",
                "-z",
            ])
            .await?;
        let mut paths = BTreeSet::new();
        for entry in head_tree.iter().chain(&index) {
            paths.insert(entry.path.clone());
        }
        for path in untracked.split_terminator('\0') {
            valid_path(path)?;
            paths.insert(path.into());
        }
        ensure!(paths.len() <= TREE_LIMIT, "Git saved-file inventory exceeds the exact snapshot bound; no partial snapshot returned.");
        let lease = self.lease.try_clone()?;
        let working = tokio::task::spawn_blocking(move || {
            paths
                .into_iter()
                .map(|path| files::working_entry(&lease, path))
                .collect()
        })
        .await
        .context("Git saved-file inventory read failed")?;
        let active_operations = self.active_context_operations()?;
        let mut snapshot = GitSnapshot {
            scope: self.scope.clone(),
            state: String::new(),
            head,
            head_ref,
            head_tree,
            index,
            working,
            status: self
                .fixed(&[
                    "status",
                    "--porcelain=v1",
                    "-z",
                    "--untracked-files=all",
                    "--ignore-submodules=all",
                ])
                .await?,
            refs,
            active_operations,
        };
        // Include raw index/config/recovery bytes: stat/intent-to-add and policy changes also stale a preview.
        let mut digest = Sha256::new();
        digest.update(serde_json::to_vec(&snapshot)?);
        digest.update(&context_guard);
        for (path, captured) in guarded_paths.iter().zip(&guarded_before) {
            ensure!(
                self.metadata_bytes(path)? == *captured,
                "Git metadata changed during snapshot."
            );
            digest.update(path.as_bytes());
            match captured {
                Some(bytes) => {
                    digest.update([1]);
                    digest.update(bytes);
                }
                None => digest.update([0]),
            }
        }
        snapshot.state = data_encoding::HEXLOWER.encode(&digest.finalize());
        ensure!(
            serde_json::to_vec(&snapshot)?.len() <= EVIDENCE_LIMIT,
            "Exact Git snapshot exceeds its response bound; no partial snapshot returned."
        );
        // Detect observed concurrent host writes. The lease only arbitrates Kanto effects;
        // it is not a filesystem transaction against hostile/non-cooperating processes.
        ensure!(
            snapshot.refs == self.refs().await?,
            "Git refs changed during snapshot."
        );
        ensure!(
            snapshot.status
                == self
                    .fixed(&[
                        "status",
                        "--porcelain=v1",
                        "-z",
                        "--untracked-files=all",
                        "--ignore-submodules=all"
                    ])
                    .await?,
            "Git status changed during snapshot."
        );
        let lease = self.lease.try_clone()?;
        let snapshot = tokio::task::spawn_blocking(move || {
            for entry in &snapshot.working {
                ensure!(
                    *entry == files::working_entry(&lease, entry.path.clone()),
                    "Saved bytes changed during snapshot."
                );
            }
            Ok::<_, anyhow::Error>(snapshot)
        })
        .await
        .context("Git saved-file inventory verification failed")??;
        for (path, captured) in guarded_paths.iter().zip(&guarded_before) {
            ensure!(
                self.metadata_bytes(path)? == *captured,
                "Git metadata changed before snapshot completion."
            );
        }
        ensure!(
            self.context_guard_bytes()? == context_guard,
            "Repository identity/private config changed during snapshot."
        );
        Ok(snapshot)
    }
}

pub(super) fn parse_index(output: &str) -> Result<Vec<GitEntry>> {
    let mut entries = Vec::new();
    let mut remaining = output;
    while !remaining.is_empty() {
        let (record, debug) = remaining
            .split_once('\0')
            .context("Invalid Git index record")?;
        let (stats, rest) = debug
            .split_once("flags: ")
            .context("Missing Git index flags")?;
        ensure!(
            stats.lines().count() == 5,
            "Invalid Git index debug fields."
        );
        let (flags, rest) = rest
            .split_once('\n')
            .context("Incomplete Git index flags")?;
        let flags = u32::from_str_radix(flags, 16)?;
        remaining = rest;
        let (meta, path) = record
            .split_once('\t')
            .context("Invalid Git index output")?;
        valid_path(path)?;
        let fields: Vec<_> = meta.split(' ').collect();
        ensure!(fields.len() == 3, "Invalid Git index entry.");
        valid_oid(fields[1])?;
        let stage = fields[2].parse::<u8>()?;
        ensure!(stage <= 3, "Invalid index stage.");
        // Intent-to-add is a working file, not a staged blob. write-tree omits it.
        if flags & 0x20000000 != 0 {
            continue;
        }
        entries.push(GitEntry {
            path: path.into(),
            mode: fields[0].into(),
            object_id: fields[1].into(),
            stage,
        });
    }
    ensure!(
        entries.len() <= TREE_LIMIT * 3,
        "Git index exceeds exact inspection bound."
    );
    Ok(entries)
}
fn parse_refs(output: &str) -> Result<Vec<GitRef>> {
    output
        .lines()
        .map(|line| {
            let parts: Vec<_> = line.split('\t').collect();
            ensure!(parts.len() == 4, "Invalid Git reference output.");
            valid_ref(parts[0])?;
            valid_oid(parts[1])?;
            if !parts[2].is_empty() {
                valid_oid(parts[2])?;
            }
            Ok(GitRef {
                name: parts[0].into(),
                object_id: parts[1].into(),
                peeled_object_id: (!parts[2].is_empty()).then(|| parts[2].into()),
                upstream: (!parts[3].is_empty()).then(|| parts[3].into()),
            })
        })
        .collect()
}

/// Parses `git worktree list --porcelain -z`: NUL fields and an empty field between records. A
/// detached worktree has no branch line. The first block is the main worktree.
pub(super) fn parse_worktrees(output: &str) -> Result<Vec<GitWorktree>> {
    let mut worktrees = Vec::new();
    for block in output.split("\0\0").filter(|block| !block.is_empty()) {
        let mut path = None;
        let mut branch = None;
        for line in block.split_terminator('\0') {
            if let Some(value) = line.strip_prefix("worktree ") {
                path = Some(value.to_owned());
            } else if let Some(value) = line.strip_prefix("branch ") {
                branch = value.strip_prefix("refs/heads/").map(str::to_owned);
            }
        }
        worktrees.push(GitWorktree {
            changed_files: None,
            path: path.context("Worktree entry has no path.")?,
            branch,
            main: worktrees.is_empty(),
        });
    }
    Ok(worktrees)
}
