//! Builds exact mutation previews and binds apply requests to their reviewed evidence.

use super::*;

pub async fn preview<A, F>(
    resources: &RuntimeResources,
    runtime: &str,
    principal: &Principal,
    request: GitPreviewRequest,
    authority: A,
) -> Result<GitPreview>
where
    A: Fn() -> F + Send + Sync + 'static,
    F: Future<Output = Result<()>> + Send,
{
    let mut bench =
        Workbench::open(resources, runtime, principal, request.scope, authority).await?;
    bench.standalone_write = true;
    let snapshot = bench.snapshot().await?;
    let mut preview = bench.preview(&snapshot, request.operation).await?;
    ensure!(
        bench.snapshot().await?.state == snapshot.state,
        "Git changed during preview. Review again."
    );
    // Mint once for a deliberately prepared intent, never in apply/retry.
    preview.request_id = uuid::Uuid::new_v4().to_string();
    ensure!(
        serde_json::to_vec(&preview)?.len() <= EVIDENCE_LIMIT,
        "Full Git preview exceeds its exact response bound."
    );
    Ok(preview)
}

impl<'a, A, F> Workbench<'a, A>
where
    A: Fn() -> F + Send + Sync + 'static,
    F: Future<Output = Result<()>> + Send,
{
    pub(super) fn require_no_attributes(&self, snapshot: &GitSnapshot) -> Result<()> {
        ensure!(
            !self.root.join(".git/info/attributes").exists(),
            "Repository attributes are not supported for branch switches and new worktrees."
        );
        let mut candidates = BTreeSet::from([".gitattributes".to_owned()]);
        for entry in &snapshot.working {
            let mut parent = std::path::Path::new(&entry.path).parent();
            while let Some(path) = parent.filter(|p| !p.as_os_str().is_empty()) {
                candidates.insert(
                    path.join(".gitattributes")
                        .to_str()
                        .context("Attribute path must be UTF-8")?
                        .to_owned(),
                );
                parent = path.parent();
            }
        }
        for path in candidates {
            ensure!(
                self.open_file(&path)?.is_none(),
                "Git attribute files are not supported for branch switches and new worktrees, even when they are ignored."
            );
        }
        Ok(())
    }
    /// Branch switches and worktrees run no executable repository hook.
    pub(super) fn require_reference_hooks_absent(&self) -> Result<()> {
        // Both operations may check out files and update references. Git is also
        // invoked with hooks disabled; unrelated hooks need not veto the action.
        for name in [
            "post-checkout",
            "post-index-change",
            "reference-transaction",
        ] {
            if let Some(file) = self.open_file(&format!(".git/hooks/{name}"))? {
                ensure!(
                    file.metadata()?.permissions().mode() & 0o111 == 0,
                    "Executable repository hooks are not supported for this Git operation: {name}."
                );
            }
        }
        Ok(())
    }

    async fn require_no_target_attributes(&self, commit: &str) -> Result<()> {
        valid_oid(commit)?;
        // Git recognizes the empty tree for either object format without
        // writing it. Only matching paths, not the whole tree, reach stdout.
        let empty_tree = if commit.len() == 40 {
            "4b825dc642cb6eb9a060e54bf8d69288fbee4904"
        } else {
            "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321"
        };
        let attributes = self
            .fixed(&[
                "diff-tree",
                "-r",
                "--name-only",
                "--no-renames",
                "--no-ext-diff",
                "--no-textconv",
                "--ignore-submodules=none",
                empty_tree,
                commit,
                "--",
                ":(icase,glob)**/.gitattributes",
            ])
            .await?;
        ensure!(
            attributes.is_empty(),
            "Git attribute files in the destination commit are not supported."
        );
        Ok(())
    }

    pub(super) async fn preview(
        &self,
        snapshot: &GitSnapshot,
        operation: GitOperation,
    ) -> Result<GitPreview> {
        self.require_standalone_mutation().await?;
        self.require_no_attributes(snapshot)?;
        self.require_reference_hooks_absent()?;
        ensure!(
            snapshot.active_operations.is_empty() && snapshot.index.iter().all(|e| e.stage == 0),
            "Finish the active Git operation/conflicts through a supported client first; no auto-resolution."
        );
        ensure!(
            snapshot.working.iter().all(|e| e.unavailable.is_none()),
            "Exact saved-file state is unavailable; mutation is disabled, not silently guessed."
        );
        let summary = match &operation {
            GitOperation::SwitchBranch { branch, object_id }
            | GitOperation::SwitchBranchWithStash { branch, object_id } => {
                let reference = branch_ref(branch)?;
                ensure!(
                    snapshot.head_ref.as_deref() != Some(reference.as_str()),
                    "Already on {branch}; nothing to switch."
                );
                let entry = snapshot
                    .refs
                    .iter()
                    .find(|r| r.name == reference)
                    .context("Branch does not exist; refresh the branch list.")?;
                ensure!(
                    entry.object_id == *object_id,
                    "Branch moved since it was shown; refresh the branch list."
                );
                self.require_no_target_attributes(object_id).await?;
                let handling = if matches!(&operation, GitOperation::SwitchBranchWithStash { .. }) {
                    ensure!(
                        snapshot.head.is_some(),
                        "Commit once before saving changes to a stash."
                    );
                    "save local changes to a stash first, and keep the stash if the switch fails"
                } else {
                    "Git refuses if local changes would be overwritten"
                };
                format!(
                    "Switch the checked-out branch from {} to {branch}; {handling}",
                    snapshot.head_ref.as_deref().unwrap_or("a detached HEAD")
                )
            }
            GitOperation::AddWorktree { branch, commit } => {
                let reference = branch_ref(branch)?;
                ensure!(
                    !snapshot.refs.iter().any(|r| r.name == reference),
                    "A branch named {branch} already exists."
                );
                self.require_commit(commit).await?;
                self.require_no_target_attributes(commit).await?;
                let path = worktree_path(branch);
                ensure!(
                    self.directory.subdirectory(&path, false).is_err(),
                    "{path} already exists."
                );
                format!("Add worktree {path} on new branch {branch}")
            }
        };
        self.mutation_command(&operation)?;
        let mut preview = GitPreview {
            request_id: String::new(),
            scope: self.scope.clone(),
            operation,
            expected_state: snapshot.state.clone(),
            summary,
            notices: vec!["Git operates only on saved disk/index bytes. Unsaved editor buffers/Undo are separate and must be retained.".into(), "No hooks, signing, clean filters or network operations. External host processes are not confined by the cooperative project lease.".into()],
        };
        // Bind the operation preview, not just the broad snapshot state.
        preview.expected_state = preview_binding(&snapshot.state, &preview)?;
        ensure!(
            serde_json::to_vec(&preview)?.len() <= EVIDENCE_LIMIT,
            "Full Git preview exceeds its exact response bound."
        );
        Ok(preview)
    }
}

pub(super) fn preview_binding(state: &str, preview: &GitPreview) -> Result<String> {
    let mut evidence = preview.clone();
    evidence.expected_state = state.into();
    evidence.request_id.clear();
    Ok(hash(&serde_json::to_vec(&(
        "kanto-git-preview-v1",
        evidence,
    ))?))
}
pub(super) fn require_preview(request: &GitApplyRequest, preview: &GitPreview) -> Result<()> {
    ensure!(
        request.scope == preview.scope
            && request.operation == preview.operation
            && request.expected_state == preview.expected_state,
        "Git preview evidence is stale or changed. No operation started; review again."
    );
    Ok(())
}
