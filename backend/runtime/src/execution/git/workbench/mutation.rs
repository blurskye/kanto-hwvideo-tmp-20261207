//! Applies the reviewed branch switch and linked worktree creation.

use super::*;

pub async fn apply<A, F>(
    resources: &RuntimeResources,
    runtime: &str,
    principal: &Principal,
    request: GitApplyRequest,
    authority: A,
) -> Result<GitApplyResult>
where
    A: Fn() -> F + Send + Sync + 'static,
    F: Future<Output = Result<()>> + Send,
{
    operations::apply(resources, runtime, principal, request, authority).await
}

impl<'a, A, F> Workbench<'a, A>
where
    A: Fn() -> F + Send + Sync + 'static,
    F: Future<Output = Result<()>> + Send,
{
    pub(super) fn mutation_command(
        &self,
        operation: &GitOperation,
    ) -> Result<crate::execution::command::CheckedCommand> {
        let command = match operation {
            GitOperation::AddWorktree { branch, commit } => self.invocation(&[
                "worktree".into(),
                "add".into(),
                "-b".into(),
                branch.clone(),
                self.root
                    .join(worktree_path(branch))
                    .to_str()
                    .context("Project path must be UTF-8")?
                    .into(),
                commit.clone(),
            ])?,
            GitOperation::SwitchBranch { branch, object_id }
            | GitOperation::SwitchBranchWithStash { branch, object_id } => {
                let target = self.invocation(&[
                    "rev-parse".into(),
                    "--verify".into(),
                    format!("refs/heads/{branch}"),
                ])?;
                let switch = self.invocation(&[
                    "switch".into(),
                    "--no-guess".into(),
                    "--no-overwrite-ignore".into(),
                    branch.clone(),
                ])?;
                let switch = if matches!(operation, GitOperation::SwitchBranchWithStash { .. }) {
                    let stash = self.invocation(&[
                        "stash".into(),
                        "push".into(),
                        "--include-untracked".into(),
                        "--message".into(),
                        "Kanto: before switching branch".into(),
                    ])?;
                    format!("{stash} && {switch}")
                } else {
                    switch
                };
                // Refuse a tip that already moved before Git resolves the live branch.
                format!(
                    "if test \"$({target})\" != {}; then printf '%s\\n' 'Branch tip changed since preview; refresh before switching.' >&2; exit 1; fi; {switch}",
                    quote(object_id),
                )
            }
        };
        super::commands::command_request(command)
    }

    pub(super) async fn effect(&self, preview: &GitPreview) -> Result<Option<&'static str>> {
        self.require_reference_hooks_absent()?;
        let request = self.mutation_command(&preview.operation)?;
        let result = self.run_command(&request, None).await?;
        if !result.ok() {
            operations::checked_command(result)?;
        }
        if matches!(&preview.operation, GitOperation::AddWorktree { .. })
            && self.exclude_worktrees().await.is_err()
        {
            return Ok(Some(WORKTREE_IGNORE_WARNING));
        }
        Ok(None)
    }
}
