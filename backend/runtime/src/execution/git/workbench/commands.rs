//! Opens an authorized workbench and runs guarded Git commands and pipelines.

use super::*;

impl<'a, A, F> Workbench<'a, A>
where
    A: Fn() -> F + Send + Sync + 'static,
    F: Future<Output = Result<()>> + Send,
{
    pub(super) async fn open(
        resources: &'a RuntimeResources,
        runtime: &str,
        principal: &'a Principal,
        scope: GitScope,
        authority: A,
    ) -> Result<Self> {
        Self::open_repository(resources, runtime, principal, scope, authority, true).await
    }
    pub(super) async fn open_read(
        resources: &'a RuntimeResources,
        runtime: &str,
        principal: &'a Principal,
        scope: GitScope,
        authority: A,
    ) -> Result<Self> {
        Self::open_repository(resources, runtime, principal, scope, authority, false).await
    }
    pub(super) async fn open_checkout(
        resources: &'a RuntimeResources,
        runtime: &str,
        principal: &'a Principal,
        scope: GitScope,
        authority: A,
    ) -> Result<Self> {
        Self::open_bound(resources, runtime, principal, scope, authority, false).await
    }
    async fn open_repository(
        resources: &'a RuntimeResources,
        runtime: &str,
        principal: &'a Principal,
        scope: GitScope,
        authority: A,
        mutation: bool,
    ) -> Result<Self> {
        let mut bench =
            Self::open_bound(resources, runtime, principal, scope, authority, mutation).await?;
        bench.git_version = bench.fixed(&["--version"]).await?;
        Ok(bench)
    }
    async fn open_bound(
        resources: &'a RuntimeResources,
        runtime: &str,
        principal: &'a Principal,
        scope: GitScope,
        authority: A,
        mutation: bool,
    ) -> Result<Self> {
        ensure!(
            !scope.runtime_id.is_empty() && scope.runtime_id == runtime,
            "Selected runtime does not match this backend."
        );
        ensure!(
            !scope.project_directory_id.is_empty() && scope.project_directory_id.len() <= 128,
            "Choose an authorized project directory."
        );
        ensure!(
            scope.chat_id.is_none_or(|id| id > 0),
            "Invalid Git chat scope."
        );
        (authority)().await?;
        context::authorize_scope(resources, principal, &scope).await?;
        let projects = Projects::new(resources.store.database.clone());
        projects
            .authorize(principal, &scope.project_directory_id)
            .await?;
        let directory = projects
            .open_frozen(principal.user_id(), &scope.project_directory_id)
            .await?;
        let lease = if mutation {
            directory.mutation_lease()?
        } else {
            directory.listing_directory(".")?
        };
        let root = std::fs::read_link(format!("/proc/self/fd/{}", lease.as_raw_fd()))?;
        ensure!(root.is_absolute(), "Project directory is unavailable.");
        let repository = Repository::open(&projects, principal, &root, &lease).await?;
        let bench = Self {
            resources,
            principal,
            scope,
            directory,
            lease,
            root,
            repository,
            git_version: String::new(),
            standalone_write: false,
            authority: std::sync::Arc::new(authority),
            git_gate: None,
            policy_revision: None,
        };
        bench.authorize().await?;
        bench.metadata_safety().await?;
        Ok(bench)
    }
    pub(super) async fn authorize(&self) -> Result<()> {
        (self.authority)().await?;
        context::authorize_scope(self.resources, self.principal, &self.scope).await?;
        let projects = Projects::new(self.resources.store.database.clone());
        projects
            .authorize(self.principal, &self.scope.project_directory_id)
            .await?;
        let current = projects
            .open_frozen(self.principal.user_id(), &self.scope.project_directory_id)
            .await?;
        ensure!(
            self.directory.same_directory(&current)?,
            "Project directory changed."
        );
        ensure!(
            std::fs::read_link(format!("/proc/self/fd/{}", self.lease.as_raw_fd()))? == self.root,
            "Project directory moved."
        );
        self.repository.authorize(&projects, self.principal).await?;
        if let Some(gate) = &self.git_gate {
            gate.recheck().await?;
        }
        if let Some(revision) = self.policy_revision {
            crate::policy::settings::ToolPolicies::new(self.resources.store.database.clone())
                .require(
                    self.principal.user_id(),
                    revision,
                    "git_mutation",
                    &crate::policy::settings::MeasuredEffect {
                        project: Some(&self.scope.project_directory_id),
                        path: None,
                        program: None,
                        host: None,
                        path_confined: false,
                        program_confined: false,
                        network_confined: false,
                    },
                )
                .await?;
        }
        Ok(())
    }
    pub(super) fn invocation(&self, args: &[String]) -> Result<String> {
        let git = crate::execution::command::system_tool("git")
            .context("Install system Git on this runtime.")?;
        // Explicit metadata/work tree; fixed executable; no prompts, global config, hooks,
        // replacement objects, lazy fetch, fsmonitor, external diff, signing or pagers.
        let mut words = vec![
            git.to_str()
                .context("System Git path must be UTF-8")?
                .to_owned(),
            format!("--git-dir={}", self.git_dir().display()),
            "--no-pager".into(),
        ];
        if self.is_bare() {
            // GIT_COMMON_DIR makes Git infer a worktree unless bare mode is explicit.
            words.push("--bare".into());
        } else {
            words.push(format!("--work-tree={}", self.root.display()));
        }
        for config in [
            "core.hooksPath=/dev/null",
            "core.fsmonitor=false",
            "core.attributesFile=/dev/null",
            "core.excludesFile=/dev/null",
            "commit.gpgSign=false",
            "tag.gpgSign=false",
            "gc.auto=0",
            "maintenance.auto=false",
            "core.quotePath=true",
            "protocol.allow=never",
        ] {
            words.extend(["-c".into(), config.into()]);
        }
        words.extend_from_slice(args);
        // Do not ask Git to rediscover/follow the .git or commondir pointer. Both
        // resolved locations were pinned through grants and revalidated above.
        Ok(format!(
            "GIT_COMMON_DIR={} GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_SYSTEM=/dev/null GIT_CONFIG_GLOBAL=/dev/null GIT_NO_REPLACE_OBJECTS=1 GIT_NO_LAZY_FETCH=1 GIT_TERMINAL_PROMPT=0 GIT_ASKPASS=/bin/false GIT_OPTIONAL_LOCKS=0 LC_ALL=C {}",
            quote(
                self.common_dir()
                    .to_str()
                    .context("Git common directory must be UTF-8")?
            ),
            words.iter().map(|s| quote(s)).collect::<Vec<_>>().join(" ")
        ))
    }
    pub(super) async fn run_command(
        &self,
        request: &crate::execution::command::CheckedCommand,
        input: Option<Vec<u8>>,
    ) -> Result<crate::execution::command::CommandResult> {
        self.authorize().await?;
        self.metadata_safety().await?;
        let stop = async {
            loop {
                tokio::select! {
                    _ = self.resources.handles.lifecycle.wait_for_stop() => bail!("Runtime stopped"),
                    _ = tokio::time::sleep(std::time::Duration::from_millis(250)) => self.authorize().await?,
                }
            }
        };
        let authority = self.effect_authority();
        let repository = self.repository.clone();
        let root = self.root.clone();
        let standalone = self.standalone_write;
        let lease = std::sync::Arc::new(self.lease.try_clone()?);
        let before_spawn: crate::projects::effect::LiveAuthority = std::sync::Arc::new(move || {
            let authority = authority.clone();
            let repository = repository.clone();
            let root = root.clone();
            let lease = lease.clone();
            Box::pin(async move {
                authority().await?;
                repository.recheck(&root, &lease, standalone).await?;
                authority().await
            })
        });
        crate::execution::command::run_authorized_with_input(
            &self.resources.handles.lifecycle,
            self.lease.try_clone()?,
            request,
            input,
            before_spawn,
            crate::execution::engine::host(),
            stop,
        )
        .await
    }

    pub(super) fn effect_authority(&self) -> crate::projects::effect::LiveAuthority {
        let resources = self.resources.clone();
        let principal = self.principal.clone();
        let scope = self.scope.clone();
        let authority = self.authority.clone();
        let gate = self.git_gate.clone();
        let from_run = gate.is_some();
        let revision = self.policy_revision;
        let repository = self.repository.clone();
        std::sync::Arc::new(move || {
            let resources = resources.clone();
            let principal = principal.clone();
            let scope = scope.clone();
            let authority = authority.clone();
            let gate = gate.clone();
            let repository = repository.clone();
            Box::pin(async move {
                authority().await?;
                context::authorize_scope(&resources, &principal, &scope).await?;
                let projects = Projects::new(resources.store.database.clone());
                projects
                    .authorize(&principal, &scope.project_directory_id)
                    .await?;
                repository.authorize(&projects, &principal).await?;
                if let Some(gate) = gate {
                    gate.recheck().await?;
                }
                if let Some(revision) = revision {
                    if !from_run {
                        crate::hooks::native::require_human_git(
                            &resources,
                            &principal,
                            &scope,
                            "git-effect",
                        )
                        .await?;
                    }
                    crate::policy::settings::ToolPolicies::new(resources.store.database.clone())
                        .require(
                            principal.user_id(),
                            revision,
                            "git_mutation",
                            &crate::policy::settings::MeasuredEffect {
                                project: Some(&scope.project_directory_id),
                                path: None,
                                program: None,
                                host: None,
                                path_confined: false,
                                program_confined: false,
                                network_confined: false,
                            },
                        )
                        .await?;
                }
                authority().await?;
                let projects = Projects::new(resources.store.database.clone());
                repository.authorize(&projects, &principal).await
            })
        })
    }

    pub(super) async fn command(&self, command: String) -> Result<String> {
        self.command_with_input(command, None).await
    }
    /// Runs fixed command text. `input` bytes (saved file content) reach stdin only.
    pub(super) async fn command_with_input(
        &self,
        command: String,
        input: Option<Vec<u8>>,
    ) -> Result<String> {
        let request = command_request(command)?;
        operations::checked_command(self.run_command(&request, input).await?)
    }
    pub(super) fn pipeline(&self, script: String) -> Result<String> {
        let bash = crate::execution::command::system_tool("bash")
            .context("Install system Bash for bounded Git pipelines with truthful exit status.")?;
        Ok(format!(
            "{} --noprofile --norc -o pipefail -c {}",
            quote(bash.to_str().context("System Bash path must be UTF-8")?),
            quote(&script)
        ))
    }
    pub(super) async fn git(&self, args: &[String]) -> Result<String> {
        self.command(self.invocation(args)?).await
    }
    pub(super) async fn fixed(&self, args: &[&str]) -> Result<String> {
        self.git(&args.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>())
            .await
    }
}

pub(super) fn command_request(
    command: String,
) -> Result<crate::execution::command::CheckedCommand> {
    crate::execution::command::CheckedCommand::new(RunCommand {
        command,
        cwd: ".".into(),
        timeout_seconds: Some(30),
        background: false,
        notify: None,
    })
}

pub(super) fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}
