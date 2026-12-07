//! The agent's way into the editor's language servers. Files are read from
//! disk, so a document is opened or brought up to date for each request.
use super::*;
use kanto_contracts::runs::access::AccessScope;

/// Open documents one chat keeps; the least recently used is closed for more.
pub(crate) const CHAT_DOCUMENTS: usize = 4;
/// Stands in for the editor client in `LanguageScope::client_epoch`.
const AGENT_EPOCH: &str = "agent";

impl LiveLanguageCaller {
    /// For an agent run. Its tool dispatch has already authorized the user, and
    /// each request still checks that the user is an admin. A language server runs
    /// project code with the daemon's rights, so only a Full access run may start one,
    /// including for automatic diagnostics.
    pub(crate) async fn for_run(
        runtime_id: String,
        identity: IdentityService,
        user_id: &str,
        access: Option<AccessScope>,
        live: crate::projects::effect::LiveAuthority,
        project: RunLanguageProject,
    ) -> Result<Self> {
        live().await?;
        ensure!(
            access.is_some_and(AccessScope::permits_unconfined_tools),
            "Language servers need Full access for this run."
        );
        ensure!(
            identity.user_role(user_id).await?.as_deref() == Some("admin"),
            "Language principal is no longer authorized."
        );
        Ok(Self {
            runtime_id,
            principal: Principal::verified(user_id.into(), "admin".into()),
            authority: LanguageAuthority::Run {
                identity,
                live,
                project,
            },
        })
    }
}

impl LanguageService {
    pub fn runtime_id(&self) -> &str {
        &self.runtime_id
    }
    /// Runs one operation on a project file as it is on disk right now. The
    /// operation is made from that text, which is returned with the result.
    /// `allowed` filters location results before any result file is read.
    pub async fn on_disk(
        &self,
        caller: &LiveLanguageCaller,
        project_directory_id: &str,
        chat_id: i64,
        path: &str,
        operation: impl FnOnce(&str) -> Result<LanguageOperation>,
        deadline: Duration,
        allowed: &(dyn Fn(&str) -> bool + Sync),
    ) -> Result<(String, LanguageResult)> {
        tokio::time::timeout(deadline, async {
            ensure!(
                caller.owner() == DocumentOwner::Agent,
                "Expected an agent caller."
            );
            caller.verify_for(&self.runtime_id).await?;
            let scope = LanguageScope {
                runtime_id: self.runtime_id.clone(),
                project_directory_id: project_directory_id.into(),
                client_epoch: AGENT_EPOCH.into(),
                chat_id: Some(chat_id),
            };
            let directory = self.authorize(caller, &scope).await?;
            validate_path(path)?;
            let (language, server_id) = match self.agent_language(path).await {
                Ok(selection) => selection,
                Err(error) => {
                    return Ok((
                        String::new(),
                        LanguageResult::Unavailable {
                            reason: error.to_string(),
                        },
                    ));
                }
            };
            let text = directory.read(path)?;
            ensure!(
                text.len() <= syntax::MAX_CONTENT,
                "Language buffer exceeds 256 KiB."
            );
            let operation = operation(&text)?;
            let (document, _open) = self
                .agent_document(caller, &scope, directory, path, &language, text.clone())
                .await?;
            let reply = self
                .lsp_within(
                    caller,
                    LanguageRequest {
                        document,
                        server_id,
                        request_id: uuid::Uuid::new_v4().to_string(),
                        operation,
                    },
                    deadline,
                    allowed,
                )
                .await?;
            Ok((text, reply.result))
        })
        .await
        .context("Language server deadline exceeded.")?
    }
    async fn agent_language(&self, path: &str) -> Result<(String, String)> {
        let extension = std::path::Path::new(path)
            .extension()
            .and_then(|e| e.to_str());
        let header = extension == Some("h");
        let language = language_id(path);
        if language != "plaintext" && !header {
            return Ok((language.into(), String::new()));
        }
        let configuration = crate::configuration::service::current(&self.database).await?;
        let editor = &configuration.preferences.editor;
        let registry = lsp::read_registry(&self.data_dir)
            .map_err(|_| anyhow::anyhow!("Trusted LSP registry is unavailable or invalid."))?;

        // Prefer a saved choice that handles this header. An unrelated saved
        // choice does not prevent the other language from using inheritance.
        if header {
            let mut compatible = ["c", "cpp"]
                .into_iter()
                .filter_map(|language| {
                    let id = preferences::choice(editor, language)?
                        .server_id
                        .as_deref()?;
                    Some((language, id))
                })
                .filter(|(language, id)| {
                    registry.iter().any(|config| {
                        config.id == *id && lsp::compatible(config, language, path).unwrap_or(false)
                    })
                });
            if let Some((language, id)) = compatible.next() {
                ensure!(
                    compatible.next().is_none(),
                    "Multiple saved language servers handle this header."
                );
                drop(compatible);
                let config = lsp::select(registry, id, language, path)?;
                return Ok((language.into(), config.id));
            }
        }

        let mut candidates = registry.iter().filter_map(|config| {
            let language = match config.language_id.as_str() {
                "c++" => "cpp",
                other => other,
            };
            if header && !matches!(language, "c" | "cpp") {
                return None;
            }
            // An unrecognized extension needs an explicit match. Headers
            // default to C, so compatible C servers need no extension list.
            let listed =
                extension.is_some_and(|ext| config.file_extensions.iter().any(|e| e == ext));
            if !(listed || (header && language == "c"))
                || !lsp::compatible(config, language, path).unwrap_or(false)
                || preferences::server_id(editor, language, &config.id).is_err()
            {
                return None;
            }
            Some((language, config.id.as_str()))
        });
        let (language, id) = candidates
            .next()
            .context("No language server handles this file type.")?;
        ensure!(
            candidates.next().is_none(),
            "Multiple compatible trusted LSP servers are registered; choose an explicit server ID."
        );
        let (language, id) = (language.to_owned(), id.to_owned());
        lsp::select(registry, &id, &language, path)?;
        Ok((language, id))
    }

    /// The chat's open document for `path`, holding exactly `text`. Keep a
    /// reference through dispatch so the document cannot be evicted in between.
    async fn agent_document(
        &self,
        caller: &LiveLanguageCaller,
        scope: &LanguageScope,
        directory: Directory,
        path: &str,
        language: &str,
        text: String,
    ) -> Result<(DocumentVersion, Arc<Document>)> {
        let principal = caller.principal();
        let serial = self.agent_documents.lock().await;
        let mine = |document: &Document| {
            document.owner == DocumentOwner::Agent
                && document.principal == principal.user_id()
                && document.scope == *scope
        };
        let existing = {
            let mut pool = self
                .documents
                .lock()
                .map_err(|_| anyhow::anyhow!("Language sessions unavailable."))?;
            let existing = pool
                .iter()
                .find(|(_, d)| {
                    mine(d)
                        && d.path == path
                        && d.language == language
                        && d.directory.same_directory(&directory).unwrap_or(false)
                })
                .map(|(id, d)| (id.clone(), d.clone()));
            if existing.is_none() && pool.values().filter(|d| mine(d)).count() >= CHAT_DOCUMENTS {
                let id = pool
                    .iter()
                    .filter(|(_, d)| {
                        mine(d) && Arc::strong_count(d) == 1 && d.state.try_lock().is_ok()
                    })
                    .min_by_key(|(_, d)| d.last_used.lock().map(|time| *time).ok())
                    .map(|(id, _)| id.clone())
                    .context("All language documents for this chat are busy; try again.")?;
                if let Some(document) = pool.remove(&id) {
                    self.cleanup.retire_document(document);
                }
            }
            existing
        };
        if let Some((id, document)) = existing {
            drop(serial);
            let revision = {
                let mut state = document.state.lock().await;
                ensure_open(&state)?;
                let current = self.authorize(caller, scope).await?;
                ensure!(
                    current.same_directory(&document.directory)?,
                    "Language project changed while waiting."
                );
                caller.verify().await?;
                if state.syntax.text != text {
                    let previous = state.syntax.revision;
                    let next = previous
                        .checked_add(1)
                        .context("Language revision exhausted.")?;
                    let end = u32::try_from(state.syntax.text.len())?;
                    state.syntax.change(
                        previous,
                        next,
                        &[TextEdit {
                            range: ByteRange { start: 0, end },
                            text,
                        }],
                    )?;
                    if let Some(server) = &mut state.server {
                        server.invalidate_diagnostics();
                    }
                }
                document.touch()?;
                state.syntax.revision
            };
            return Ok((
                DocumentVersion {
                    scope: scope.clone(),
                    document_id: id,
                    revision,
                },
                document,
            ));
        }
        let current = self.authorize(caller, scope).await?;
        ensure!(
            directory.same_directory(&current)?,
            "Language project changed before opening the document."
        );
        caller.verify().await?;
        let (opened, document) = self.open_document(
            principal,
            DocumentOwner::Agent,
            directory,
            OpenDocument {
                scope: scope.clone(),
                path: path.into(),
                language: language.into(),
                revision: 1,
                content: text,
            },
        )?;
        Ok((opened.document, document))
    }
}
