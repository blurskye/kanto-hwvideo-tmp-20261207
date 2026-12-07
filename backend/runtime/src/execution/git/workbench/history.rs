//! Exact commit batches and ref-bound, read-only graph pages. This guard deliberately
//! says nothing about saved files/index cleanliness and cannot authorize a mutation.
use super::*;
use base64::Engine;

const PAGE_LIMIT: u16 = 100;
const SKIP_LIMIT: u32 = 100_000;
// Base64 (including the utility's line wrapping) stays below the protected
// runner's 256 KiB stdout limit. Individual objects retain the 128 KiB bound.
const BATCH_LIMIT: usize = 160 * 1024;
const BATCH_HEADER_LIMIT: usize = 128;
const HISTORY_METADATA: [&str; 4] = ["HEAD", "config", "packed-refs", "shallow"];

#[derive(Debug)]
pub enum HistoryError {
    PageTooLarge,
    StaleCursor,
}

impl std::fmt::Display for HistoryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::PageTooLarge => "Exact Git graph page exceeds its response bound; request a smaller page. No clipped result returned.",
            Self::StaleCursor => "Git refs/HEAD/history metadata changed; discard the old graph cursor and refresh. No mixed-revision page returned.",
        })
    }
}

impl std::error::Error for HistoryError {}

struct HistoryObservation {
    guard: GitHistoryGuard,
    head: Option<String>,
    head_ref: Option<String>,
    refs: Vec<GitRef>,
    shallow: Vec<String>,
}

impl<'a, A, F> Workbench<'a, A>
where
    A: Fn() -> F + Send + Sync + 'static,
    F: Future<Output = Result<()>> + Send,
{
    async fn history(
        &self,
        skip: u32,
        limit: u16,
        head: Option<&str>,
    ) -> Result<(Vec<GitCommit>, bool)> {
        let args = revision_page_args(skip, limit, head)?;
        let shallow = self.metadata_bytes("shallow")?;
        let output = self.git(&args).await?;
        let ids = parse_revision_page(&output, usize::from(limit) + 1)?;
        let commits = self
            .commits(&ids[..ids.len().min(usize::from(limit))])
            .await?;
        ensure!(
            self.metadata_bytes("shallow")? == shallow,
            "Shallow history changed while inspecting; no mixed traversal returned."
        );
        let more = commits.len() < ids.len();
        Ok((commits, more))
    }

    pub(super) async fn guarded_refs(&self) -> Result<GitRefs> {
        let before = self.history_observation().await?;
        let after = self.history_observation().await?;
        require_history_guard(&before.guard, &after.guard)?;
        Ok(GitRefs {
            scope: self.scope.clone(),
            head_ref: before.head_ref,
            refs: before.refs,
        })
    }

    pub(super) async fn graph(
        &self,
        cursor: Option<&GitHistoryCursor>,
        limit: u16,
    ) -> Result<GitHistoryPage> {
        let skip = cursor.map_or(0, |cursor| cursor.skip);
        validate_page(skip, limit)?;
        let before = self.history_observation().await?;
        if let Some(cursor) = cursor {
            require_history_guard(&cursor.guard, &before.guard)?;
        }
        self.graph_from_observation(before, skip, limit).await
    }

    async fn graph_from_observation(
        &self,
        before: HistoryObservation,
        skip: u32,
        limit: u16,
    ) -> Result<GitHistoryPage> {
        let (commits, more) = self.history(skip, limit, before.head.as_deref()).await?;
        let after = self.history_observation().await?;
        require_history_guard(&before.guard, &after.guard)?;
        let mut page = GitHistoryPage {
            scope: self.scope.clone(),
            guard: before.guard,
            head: before.head,
            head_ref: before.head_ref,
            refs: before.refs,
            shallow: before.shallow,
            commits: Vec::new(),
            next_cursor: None,
        };
        // Grow the empty JSON page by whole entries and replace its null cursor
        // only when this prefix leaves commits for the next page.
        let mut bytes = serde_json::to_vec(&GitQueryResult::Graph(page.clone()))?.len();
        if bytes > EVIDENCE_LIMIT {
            return Err(HistoryError::PageTooLarge.into());
        }
        let mut keep = 0;
        for (index, commit) in commits.iter().enumerate() {
            bytes += serde_json::to_vec(commit)?.len() + if index == 0 { 0 } else { 1 };
            if bytes > EVIDENCE_LIMIT {
                break;
            }
            let count = index + 1;
            let cursor_bytes = if more || count < commits.len() {
                serde_json::to_vec(&GitHistoryCursor {
                    guard: page.guard.clone(),
                    skip: skip + u32::try_from(count)?,
                })?
                .len()
                    - "null".len()
            } else {
                0
            };
            if bytes + cursor_bytes <= EVIDENCE_LIMIT {
                keep = count;
            }
        }
        if !commits.is_empty() && keep == 0 {
            return Err(HistoryError::PageTooLarge.into());
        }
        let keep_count = u32::try_from(keep)?;
        page.next_cursor =
            continuation(skip, keep_count, more || keep < commits.len())?.map(|skip| {
                GitHistoryCursor {
                    guard: page.guard.clone(),
                    skip,
                }
            });
        page.commits = commits.into_iter().take(keep).collect();
        Ok(page)
    }

    async fn history_observation(&self) -> Result<HistoryObservation> {
        self.authorize().await?;
        self.metadata_safety().await?;
        let context_guard = self.context_guard_bytes()?;
        let captured = HISTORY_METADATA
            .iter()
            .map(|path| self.metadata_bytes(path))
            .collect::<Result<Vec<_>>>()?;
        let refs = self.refs().await?;
        let head_text =
            std::str::from_utf8(captured[0].as_deref().context("Git HEAD is unavailable")?)?;
        let (head_ref, head) = resolve_history_head(head_text, &refs, captured[2].as_deref())?;
        if let Some(name) = &head_ref {
            if head.is_none() {
                ensure!(
                    self.metadata_file(name)?.is_none(),
                    "HEAD refers to an unavailable/broken ref, not an unborn branch."
                );
            }
        }
        let shallow = parse_shallow(captured[3].as_deref())?;
        for (path, bytes) in HISTORY_METADATA.iter().zip(&captured) {
            ensure!(
                self.metadata_bytes(path)? == *bytes,
                "Git history metadata changed during observation."
            );
        }
        // Scope/principal/root and exact observed metadata are part of the binding.
        // This is an observational guard, not a persisted ref snapshot or a claim
        // that external host writers obey the cooperative lease (including ABA).
        ensure!(
            self.context_guard_bytes()? == context_guard,
            "Repository identity/private config changed during history observation."
        );
        let mut digest = Sha256::new();
        digest.update(&context_guard);
        digest.update(serde_json::to_vec(&(
            "kanto-git-history-v1",
            &self.scope,
            self.principal.user_id(),
            &self.root,
            &refs,
        ))?);
        for (path, bytes) in HISTORY_METADATA.iter().zip(&captured) {
            digest.update(path.as_bytes());
            match bytes {
                Some(bytes) => {
                    digest.update([1]);
                    digest.update((bytes.len() as u64).to_le_bytes());
                    digest.update(bytes);
                }
                None => digest.update([0]),
            }
        }
        let state = data_encoding::HEXLOWER.encode(&digest.finalize());
        Ok(HistoryObservation {
            guard: GitHistoryGuard { state },
            head,
            head_ref,
            refs,
            shallow,
        })
    }

    pub(super) async fn commits(&self, ids: &[String]) -> Result<Vec<GitCommit>> {
        let mut input = batch_input(ids)?;
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        // Preflight exact types/sizes before requesting contents. Neither path uses
        // --filters/--textconv; the fixed invocation disables replacement/lazy fetch.
        let check = self.pipeline(format!(
            "printf '%s' {} | {}",
            quote(&input),
            self.invocation(&["cat-file".into(), "--batch-check".into()])?
        ))?;
        let sizes = parse_batch_check(&self.command(check).await?, ids)?;
        let ids = &ids[..sizes.len()];
        input.truncate(ids.iter().map(|id| id.len() + 1).sum());
        let base64 = crate::execution::command::system_tool("base64")?;
        let command = self.pipeline(format!(
            "printf '%s' {} | {} | {}",
            quote(&input),
            self.invocation(&["cat-file".into(), "--batch".into()])?,
            quote(
                base64
                    .to_str()
                    .context("System base64 path must be UTF-8")?
            )
        ))?;
        let encoded = self.command(command).await?;
        let bytes = decode_batch(&encoded)?;
        parse_batch(&bytes, ids, &sizes)
    }
}

fn continuation(skip: u32, count: u32, more: bool) -> Result<Option<u32>> {
    let next = more.then_some(skip + count);
    ensure!(next.is_none_or(|skip| skip <= SKIP_LIMIT), "History continuation exceeds the bounded traversal offset; no false end-of-history returned.");
    Ok(next)
}

#[cfg(test)]
mod continuation_tests {
    use super::*;

    #[test]
    fn history_never_returns_an_unusable_continuation() {
        assert!(continuation(SKIP_LIMIT, 1, true).is_err());
        assert_eq!(continuation(SKIP_LIMIT, 1, false).unwrap(), None);
        assert_eq!(
            continuation(SKIP_LIMIT - 1, 1, true).unwrap(),
            Some(SKIP_LIMIT)
        );
    }
}

fn validate_page(skip: u32, limit: u16) -> Result<()> {
    ensure!(
        (1..=PAGE_LIMIT).contains(&limit) && skip <= SKIP_LIMIT,
        "History page is out of bounds."
    );
    Ok(())
}

fn revision_page_args(skip: u32, limit: u16, head: Option<&str>) -> Result<Vec<String>> {
    validate_page(skip, limit)?;
    // Shared refs are authorized through common metadata; another worktree's
    // private HEAD/index is not authority implied by this checkout's scope.
    let mut args = vec![
        "rev-list".into(),
        "--single-worktree".into(),
        "--all".into(),
        "--topo-order".into(),
        format!("--skip={skip}"),
        format!("--max-count={}", u32::from(limit) + 1),
    ];
    // --all does not include an otherwise unreachable detached HEAD. A captured
    // full OID avoids failing on unborn HEAD or resolving today's symbolic HEAD.
    if let Some(head) = head {
        valid_oid(head)?;
        args.push(head.into());
    }
    Ok(args)
}

fn parse_revision_page(output: &str, limit: usize) -> Result<Vec<String>> {
    ensure!(
        output.is_empty() || output.ends_with('\n'),
        "Incomplete Git revision page."
    );
    let mut ids = Vec::new();
    let mut seen = BTreeSet::new();
    for id in output.split_terminator('\n') {
        valid_oid(id)?;
        ensure!(
            ids.len() < limit && seen.insert(id),
            "Invalid/duplicate Git revision page record."
        );
        ids.push(id.into());
    }
    Ok(ids)
}

fn batch_input(ids: &[String]) -> Result<String> {
    ensure!(
        ids.len() <= usize::from(PAGE_LIMIT),
        "Commit batch is out of bounds."
    );
    let mut input = String::new();
    for id in ids {
        valid_oid(id)?;
        input.push_str(id);
        input.push('\n');
    }
    Ok(input)
}

fn batch_header(header: &[u8], expected: &str) -> Result<usize> {
    ensure!(
        header.len() <= BATCH_HEADER_LIMIT,
        "Git batch header exceeds its bound."
    );
    let header = std::str::from_utf8(header).context("Invalid Git batch header bytes")?;
    let fields: Vec<_> = header.split(' ').collect();
    ensure!(
        fields.first().copied() == Some(expected),
        "Git batch returned a different object ID."
    );
    if fields.len() == 2 {
        // cat-file can exit successfully while an individual request is missing.
        // Other error records (ambiguous/filtered/etc.) must not become commits.
        bail!("Git commit {expected} is unavailable (batch error record).");
    }
    ensure!(
        fields.len() == 3 && fields[1] == "commit",
        "Git batch object is not a commit."
    );
    ensure!(
        !fields[2].is_empty() && fields[2].bytes().all(|byte| byte.is_ascii_digit()),
        "Invalid Git batch byte size."
    );
    let size: usize = fields[2].parse().context("Git batch byte size overflow")?;
    Ok(size)
}

fn parse_batch_check(output: &str, ids: &[String]) -> Result<Vec<usize>> {
    ensure!(
        output.is_empty() || output.ends_with('\n'),
        "Incomplete Git batch-check output."
    );
    let headers: Vec<_> = output.split_terminator('\n').collect();
    ensure!(
        headers.len() == ids.len(),
        "Git batch-check record count differs from the request."
    );
    let mut total = 0usize;
    let mut sizes = Vec::new();
    for (header, id) in headers.into_iter().zip(ids) {
        let size = batch_header(header.as_bytes(), id)?;
        if size > FILE_LIMIT || total + header.len() + 2 + size > BATCH_LIMIT {
            if sizes.is_empty() {
                return Err(HistoryError::PageTooLarge.into());
            }
            break;
        }
        total += header.len() + 2 + size;
        sizes.push(size);
    }
    Ok(sizes)
}

fn decode_batch(encoded: &str) -> Result<Vec<u8>> {
    let encoded: String = encoded
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    ensure!(
        encoded.len() <= BATCH_LIMIT.div_ceil(3) * 4,
        "Encoded Git batch exceeds its exact byte bound."
    );
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .context("Invalid exact Git batch transport")?;
    ensure!(
        bytes.len() <= BATCH_LIMIT,
        "Git batch exceeds its exact byte bound."
    );
    Ok(bytes)
}

fn parse_batch(bytes: &[u8], ids: &[String], sizes: &[usize]) -> Result<Vec<GitCommit>> {
    ensure!(
        bytes.len() <= BATCH_LIMIT && sizes.len() == ids.len(),
        "Git batch evidence is out of bounds."
    );
    let mut cursor = 0usize;
    let mut commits = Vec::with_capacity(ids.len());
    for (id, checked_size) in ids.iter().zip(sizes) {
        let rest = &bytes[cursor..];
        let header_size = rest
            .iter()
            .take(BATCH_HEADER_LIMIT + 1)
            .position(|byte| *byte == b'\n')
            .context("Incomplete/oversized Git batch header")?;
        let size = batch_header(&rest[..header_size], id)?;
        ensure!(
            size == *checked_size && size <= FILE_LIMIT,
            "Git batch object size changed after preflight."
        );
        cursor += header_size + 1;
        let end = cursor
            .checked_add(size)
            .context("Git batch offset overflow")?;
        ensure!(
            end < bytes.len() && bytes[end] == b'\n',
            "Incomplete Git batch object or missing record terminator."
        );
        // Content can contain any number of LF/NUL/CR bytes or header-like text.
        // Only the declared byte size frames the next record; UTF-8 is validated
        // afterwards because the existing public commit DTO is exact text-only.
        let object = std::str::from_utf8(&bytes[cursor..end])
            .context("Non-UTF-8 commit cannot be represented as exact text")?;
        commits.push(parse_commit(id, object)?);
        cursor = end + 1;
    }
    ensure!(
        cursor == bytes.len(),
        "Unexpected trailing Git batch bytes/records."
    );
    Ok(commits)
}

pub(super) fn parse_commit(id: &str, output: &str) -> Result<GitCommit> {
    valid_oid(id)?;
    let (headers, message) = output
        .split_once("\n\n")
        .context("Invalid Git commit object")?;
    let mut parents = Vec::new();
    let mut tree = None;
    let mut author = None;
    let mut timestamp = None;
    for line in headers.split('\n') {
        if let Some(value) = line.strip_prefix("tree ") {
            valid_oid(value)?;
            ensure!(
                value.len() == id.len() && tree.is_none(),
                "Invalid/duplicate commit tree."
            );
            tree = Some(value.into());
        }
        if let Some(value) = line.strip_prefix("parent ") {
            valid_oid(value)?;
            ensure!(
                value.len() == id.len(),
                "Commit parent object format differs from its commit."
            );
            parents.push(value.into());
        }
        if let Some(value) = line.strip_prefix("author ") {
            ensure!(author.is_none(), "Duplicate commit author.");
            let (identity_time, _) = value
                .rsplit_once(' ')
                .context("Invalid Git author timezone")?;
            let (identity, time) = identity_time
                .rsplit_once(' ')
                .context("Invalid Git author time")?;
            author = Some(identity.into());
            timestamp = Some(time.parse()?);
        }
    }
    Ok(GitCommit {
        object_id: id.into(),
        parents,
        tree: tree.context("Missing commit tree")?,
        author: author.context("Missing commit author")?,
        timestamp: timestamp.context("Missing commit time")?,
        subject: message.lines().next().unwrap_or("").into(),
        message: message.into(),
    })
}

pub(super) fn resolve_history_head(
    head_text: &str,
    refs: &[GitRef],
    packed: Option<&[u8]>,
) -> Result<(Option<String>, Option<String>)> {
    let head_text = head_text.trim();
    if let Some(name) = head_text.strip_prefix("ref: ") {
        ensure!(
            name.starts_with("refs/heads/"),
            "Unsupported symbolic HEAD."
        );
        valid_ref(name)?;
        let id = refs
            .iter()
            .find(|r| r.name == name)
            .map(|r| r.object_id.clone());
        if id.is_none() {
            if let Some(packed) = packed {
                let packed = std::str::from_utf8(packed)?;
                ensure!(
                    !packed.lines().any(|line| line
                        .split_once(' ')
                        .is_some_and(|(_, reference)| reference == name)),
                    "Packed HEAD ref is unavailable, not unborn."
                );
            }
        }
        Ok((Some(name.into()), id))
    } else {
        valid_oid(head_text)?;
        Ok((None, Some(head_text.into())))
    }
}

pub(super) fn parse_shallow(bytes: Option<&[u8]>) -> Result<Vec<String>> {
    let Some(bytes) = bytes else {
        return Ok(Vec::new());
    };
    parse_revision_page(std::str::from_utf8(bytes)?, 4096)
}

fn require_history_guard(expected: &GitHistoryGuard, current: &GitHistoryGuard) -> Result<()> {
    if expected != current {
        return Err(HistoryError::StaleCursor.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
