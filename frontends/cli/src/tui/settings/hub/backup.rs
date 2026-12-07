//! Portable import uses the exact plan and item keys returned by the selected machine.
use super::{
    rows::{Control, Row},
    *,
};
use crate::tui::{Completion, RequestKind, TuiApp};
use kanto_contracts::data_maintenance::*;

const PREVIEW_ERROR: &str = "Couldn't preview the import.";
const IMPORT_ERROR: &str = "Couldn't import.";
const CHECK_ERROR: &str = "Couldn't check the import.";
const DISCARD_ERROR: &str = "Couldn't discard the import.";
const CHECK: &str = "See what was imported";

#[derive(Default)]
pub(super) struct State {
    staged: Option<(PortableBackup, Vec<(String, String)>)>,
    preview: Option<ImportPreview>,
    decisions: Vec<ImportDecision>,
    pending: bool,
    unknown: Option<ApplyImportRequest>,
    checked_unapplied: bool,
    result: Option<ImportResult>,
}
impl State {
    pub(super) fn blocks_close(&self) -> bool {
        self.pending || self.unknown.is_some()
    }

    pub(super) fn rows(&self) -> Vec<Row> {
        let lock = |row: Row| if self.pending { row.locked() } else { row };
        let button = Row::new(Id::ImportFile, "Import an export", "", Control::Action);
        let mut rows = vec![if self.unknown.is_some() {
            button.locked()
        } else {
            lock(button)
        }];
        if self.staged.is_some() {
            rows.push(lock(Row::new(
                Id::ImportBot,
                "Add chats to",
                "Choose a bot",
                Control::Choice,
            )));
        }
        if let Some(plan) = &self.preview {
            rows.push(Row::read(
                format!("{} items · {} messages", plan.items, plan.messages),
                "",
            ));
            if let Some(reason) = &plan.blocked_reason {
                rows.push(Row::note(reason.clone(), ""));
            }
            for collision in &plan.collisions {
                let value = self.decisions.iter().find(|d| d.key == collision.key);
                let row = Row::new(
                    Id::ImportCollision(collision.key.position),
                    &collision.name,
                    match value.map(|d| d.choice) {
                        Some(ImportChoice::Skip) => "Skip",
                        Some(ImportChoice::KeepBoth) => "Keep both",
                        Some(ImportChoice::Replace) => "Replace",
                        None => "Choose",
                    },
                    Control::Choice,
                )
                .hint(format!("Keep both as {}", collision.copy_name));
                rows.push(if self.unknown.is_some() {
                    row.locked()
                } else {
                    lock(row)
                });
            }
            let apply = Row::new(
                Id::ImportApply,
                if self.unknown.is_some() && !self.checked_unapplied {
                    CHECK
                } else {
                    "Import"
                },
                "",
                Control::Action,
            );
            rows.push(if !plan.ready(&self.decisions) {
                apply.locked()
            } else {
                lock(apply)
            });
        }
        if (self.unknown.is_none() || self.checked_unapplied)
            && (self.staged.is_some() || self.preview.is_some())
        {
            rows.push(lock(Row::new(
                Id::ImportDiscard,
                "Discard import",
                "",
                Control::Action,
            )));
        }
        if let Some(result) = &self.result {
            if let Some(text) =
                imported_text(result.new_chat_ids.len(), result.imported_agent_ids.len())
            {
                rows.push(Row::note(text, ""));
            }
        }
        rows
    }

    pub(super) fn options(&self, id: &Id) -> Vec<Opt> {
        match id {
            Id::ImportBot => self
                .staged
                .as_ref()
                .into_iter()
                .flat_map(|(_, bots)| bots)
                .map(|(id, name)| option(id, name))
                .collect(),
            Id::ImportCollision(position) => {
                let replace = self.preview.as_ref().is_some_and(|plan| {
                    plan.collisions
                        .iter()
                        .any(|c| c.key.position == *position && c.can_replace)
                });
                let mut options = vec![option("skip", "Skip")];
                if replace {
                    options.push(option("replace", "Replace"));
                }
                options.push(option("keep", "Keep both"));
                options
            }
            _ => Vec::new(),
        }
    }

    fn choose(&mut self, position: u16, choice: ImportChoice) {
        if self.pending || self.unknown.is_some() {
            return;
        }
        if let Some(collision) = self
            .preview
            .as_ref()
            .and_then(|p| p.collisions.iter().find(|c| c.key.position == position))
        {
            self.decisions.retain(|d| d.key != collision.key);
            self.decisions.push(ImportDecision {
                key: collision.key.clone(),
                choice,
            });
        }
    }

    fn apply(&self) -> Option<ApplyImportRequest> {
        if self.pending {
            return None;
        }
        if let Some(req) = &self.unknown {
            return Some(ApplyImportRequest {
                observe_only: !self.checked_unapplied,
                ..req.clone()
            });
        }
        let plan = self.preview.as_ref()?;
        plan.ready(&self.decisions)
            .then(|| plan.apply_request(&self.decisions, false))
    }
}

/// Same wording as the web import result: counted nouns, nothing when nothing was added.
fn imported_text(chats: usize, agents: usize) -> Option<String> {
    let count = |n: usize, noun: &str| format!("{n} {noun}{}", if n == 1 { "" } else { "s" });
    match (chats, agents) {
        (0, 0) => None,
        (chats, 0) => Some(format!("Imported {}", count(chats, "chat"))),
        (0, agents) => Some(format!("Imported {}", count(agents, "agent"))),
        (chats, agents) => Some(format!(
            "Imported {} and {}",
            count(chats, "chat"),
            count(agents, "agent")
        )),
    }
}

fn option(value: &str, label: &str) -> Opt {
    Opt {
        value: value.into(),
        label: label.into(),
        hint: None,
    }
}

enum Job {
    File(String),
    Preview(ImportPreviewRequest),
    Apply(ApplyImportRequest),
    Cancel(ApplyImportRequest),
}
pub(in crate::tui) enum Reply {
    Staged(PortableBackup, Vec<(String, String)>),
    Preview(Result<ImportPreview, ClientError>),
    Apply(
        ApplyImportRequest,
        Result<Option<ImportResult>, ClientError>,
    ),
    Cancel(Result<ImportResult, ClientError>),
}

async fn execute(owner: &RequestOwner, job: Job) -> Reply {
    let client = owner.session.connection();
    match job {
        Job::File(path) => {
            let backup = tokio::task::spawn_blocking(move || {
                let bytes =
                    kanto_platform::selected_file::read_bounded(path.as_ref(), MAX_BACKUP_BYTES)
                        .ok()?;
                serde_json::from_slice::<PortableBackup>(&bytes).ok()
            })
            .await
            .ok()
            .flatten();
            let Some(backup) = backup else {
                return Reply::Preview(Err(ClientError::InvalidRequest));
            };
            if matches!(&backup.data, PortableData::Transcripts(_)) {
                match client.bots().await {
                    Ok(bots) if !bots.is_empty() => {
                        Reply::Staged(backup, bots.into_iter().map(|b| (b.id, b.name)).collect())
                    }
                    _ => Reply::Preview(Err(ClientError::InvalidRequest)),
                }
            } else {
                Reply::Preview(
                    client
                        .preview_import(ImportPreviewRequest {
                            backup,
                            destination_bot_id: None,
                        })
                        .await,
                )
            }
        }
        Job::Preview(request) => Reply::Preview(client.preview_import(request).await),
        Job::Apply(request) => {
            let result = if request.observe_only {
                client.observe_import(request.clone()).await
            } else {
                client.apply_import_outcome(request.clone()).await
            };
            Reply::Apply(request, result)
        }
        Job::Cancel(request) => Reply::Cancel(client.cancel_import(request).await),
    }
}

impl TuiApp {
    fn backup_job(&mut self, job: Job) -> anyhow::Result<()> {
        let tab = self.selected_id();
        let owner = self.sessions.capture_request(tab, RequestKind::Mutation)?;
        let hub = &mut self.selected_mut().transcript.settings.hub;
        hub.backup.pending = true;
        hub.clear_error(&Id::ImportFile);
        hub.clear_error(&Id::ImportApply);
        let sender = self.sender.clone();
        if let Some(runtime) = self.state.runtime.clone() {
            runtime.spawn(async move {
                let result = execute(&owner, job).await;
                let _ = sender.send(Completion::Backup(owner, result));
            });
        } else {
            let reply = match job {
                Job::Apply(request) => Reply::Apply(request, Err(ClientError::Offline)),
                Job::Cancel(_) => Reply::Cancel(Err(ClientError::Offline)),
                _ => Reply::Preview(Err(ClientError::Offline)),
            };
            self.backup_reply(owner, reply);
        }
        Ok(())
    }

    pub(super) fn backup_activate(&mut self, id: Id) -> anyhow::Result<()> {
        let hub = &mut self.selected_mut().transcript.settings.hub;
        if hub.backup.pending {
            return Ok(());
        }
        match id {
            Id::ImportFile if hub.backup.unknown.is_none() => {
                hub.open_text(id, "Import file path", "", false)
            }
            Id::ImportBot => hub.open_choice(id, "Add chats to", None),
            Id::ImportDiscard => {
                if let Some(request) = &hub.backup.unknown {
                    if hub.backup.checked_unapplied {
                        let request = request.clone();
                        return self.backup_job(Job::Cancel(request));
                    }
                } else {
                    hub.backup = State::default();
                    hub.clear_error(&Id::ImportFile);
                    hub.clear_error(&Id::ImportApply);
                }
            }
            Id::ImportCollision(position) if hub.backup.unknown.is_none() => {
                if let Some(collision) =
                    hub.backup.preview.as_ref().and_then(|plan| {
                        plan.collisions.iter().find(|c| c.key.position == position)
                    })
                {
                    let title = collision.name.clone();
                    hub.open_choice(id, &title, None);
                }
            }
            Id::ImportApply => {
                if let Some(request) = hub.backup.apply() {
                    return self.backup_job(Job::Apply(request));
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn backup_preview_file(&mut self, path: String) -> anyhow::Result<()> {
        let hub = &mut self.selected_mut().transcript.settings.hub;
        if hub.backup.blocks_close() {
            return Ok(());
        }
        if path.trim().is_empty() {
            hub.text_error(PREVIEW_ERROR);
            return Ok(());
        }
        hub.set_modal(None);
        self.backup_job(Job::File(path))
    }

    pub(super) fn backup_choose(&mut self, id: Id, value: String) -> anyhow::Result<()> {
        let hub = &mut self.selected_mut().transcript.settings.hub;
        match id {
            Id::ImportCollision(position) => match value.as_str() {
                "skip" => hub.backup.choose(position, ImportChoice::Skip),
                "keep" => hub.backup.choose(position, ImportChoice::KeepBoth),
                "replace" => hub.backup.choose(position, ImportChoice::Replace),
                _ => {}
            },
            Id::ImportBot if !hub.backup.blocks_close() => {
                if let Some((backup, _)) = hub
                    .backup
                    .staged
                    .as_ref()
                    .filter(|(_, bots)| bots.iter().any(|(id, _)| id == &value))
                {
                    let request = ImportPreviewRequest {
                        backup: backup.clone(),
                        destination_bot_id: Some(value),
                    };
                    return self.backup_job(Job::Preview(request));
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(in crate::tui) fn backup_reply(&mut self, owner: RequestOwner, reply: Reply) {
        let selected = self.selected_id() == owner.tab;
        self.sessions.with_request(&owner, |chat| {
            let hub = &mut chat.transcript.settings.hub;
            if !hub.backup.pending {
                return;
            }
            hub.backup.pending = false;
            match reply {
                Reply::Staged(backup, bots) => {
                    hub.clear_error(&Id::ImportFile);
                    hub.backup = State {
                        staged: Some((backup, bots)),
                        ..State::default()
                    };
                    if selected
                        && hub.visible
                        && hub.section() == Section::Backup
                        && hub.modal().is_none()
                    {
                        hub.open_choice(Id::ImportBot, "Add chats to", None);
                    }
                }
                Reply::Preview(Ok(preview)) => {
                    hub.clear_error(&Id::ImportFile);
                    hub.backup = State {
                        preview: Some(preview),
                        ..State::default()
                    };
                }
                Reply::Preview(Err(_)) => hub.set_error(Id::ImportFile, PREVIEW_ERROR.into()),
                Reply::Apply(_, Ok(Some(result))) | Reply::Cancel(Ok(result)) => {
                    hub.clear_error(&Id::ImportApply);
                    hub.backup = State {
                        result: (result.outcome == MaintenanceOutcome::Applied).then_some(result),
                        ..State::default()
                    };
                }
                Reply::Apply(request, Ok(None)) => {
                    hub.backup.unknown = Some(ApplyImportRequest {
                        observe_only: false,
                        ..request
                    });
                    hub.backup.checked_unapplied = true;
                    hub.set_error(
                        Id::ImportApply,
                        "No import result yet. Retry or discard the import.".into(),
                    );
                }
                Reply::Cancel(Err(_)) => hub.set_error(Id::ImportApply, DISCARD_ERROR.into()),
                Reply::Apply(request, Err(error)) => {
                    let message = if request.observe_only {
                        CHECK_ERROR
                    } else {
                        IMPORT_ERROR
                    };
                    if request.observe_only
                        || !kanto_client::data_maintenance::import_apply_refused(&error)
                    {
                        hub.backup.unknown = Some(request);
                        hub.backup.checked_unapplied = false;
                    }
                    hub.set_error(Id::ImportApply, message.into());
                }
            }
        });
        let _ = self.sessions.finish_request(&owner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::{
        test_support::{dump_terminal_scene, screen},
        tests::app,
    };

    fn plan() -> ImportPreview {
        ImportPreview {
            id: "fixture-plan".into(),
            revision: 4,
            expires_at: i64::MAX,
            items: 2,
            messages: 0,
            can_apply: true,
            blocked_reason: None,
            preservation: vec![],
            collisions: ["Research", "Review"]
                .into_iter()
                .enumerate()
                .map(|(position, name)| ImportCollision {
                    key: ImportItemKey {
                        preview_id: "fixture-plan".into(),
                        revision: 4,
                        kind: ImportItemKind::AgentProfile,
                        position: position as u16,
                    },
                    name: name.into(),
                    copy_name: format!("{name} (2)"),
                    can_replace: false,
                })
                .collect(),
        }
    }

    #[test]
    fn an_observed_unapplied_import_can_be_retried_but_discard_waits_for_cancellation() {
        let mut app = app();
        let tab = app.selected_id();
        let backup = &mut app.selected_mut().transcript.settings.hub.backup;
        backup.preview = Some(plan());
        backup.choose(0, ImportChoice::Skip);
        backup.choose(1, ImportChoice::KeepBoth);
        let request = backup.apply().unwrap();
        backup.unknown = Some(request.clone());
        let check = backup.apply().unwrap();
        assert!(check.observe_only);
        backup.pending = true;
        let owner = app
            .sessions
            .capture_request(tab, RequestKind::Mutation)
            .unwrap();
        app.backup_reply(owner, Reply::Apply(check, Ok(None)));

        let backup = &app.selected().transcript.settings.hub.backup;
        assert!(backup.blocks_close());
        assert_eq!(backup.apply(), Some(request.clone()));
        assert!(backup
            .rows()
            .iter()
            .any(|row| row.id == Id::ImportDiscard && row.enabled));
        app.backup_activate(Id::ImportDiscard).unwrap();
        let backup = &mut app.selected_mut().transcript.settings.hub.backup;
        assert!(backup.blocks_close());
        backup.pending = true;
        let owner = app
            .sessions
            .capture_request(tab, RequestKind::Mutation)
            .unwrap();
        app.backup_reply(
            owner,
            Reply::Cancel(Ok(ImportResult {
                preview_id: request.preview_id,
                expected_revision: request.expected_revision,
                decisions: request.decisions,
                outcome: MaintenanceOutcome::Cancelled,
                new_chat_ids: vec![],
                imported_agent_ids: vec![],
                verified: true,
            })),
        );
        let backup = &app.selected().transcript.settings.hub.backup;
        assert!(!backup.blocks_close());
        assert!(backup.apply().is_none());
    }

    #[test]
    fn dump_scenes_import_plan_uses_both_choices_and_checks_the_same_result() {
        let mut app = app();
        app.open_settings_hub(Section::Backup).unwrap();
        let tab = app.selected_id();
        let capture = |app: &mut TuiApp, name| {
            if let Some(dir) = std::env::var_os("KANTO_TUI_DUMP_DIR") {
                dump_terminal_scene(std::path::Path::new(&dir), name, app);
            }
        };
        app.backup_activate(Id::ImportFile).unwrap();
        capture(&mut app, "settings-backup-file");
        app.backup_preview_file("/unavailable.json".into()).unwrap();
        assert!(screen(&mut app, 80, 24).contains(PREVIEW_ERROR));
        capture(&mut app, "settings-backup-preview-error");

        let owner = app
            .sessions
            .capture_request(tab, RequestKind::Mutation)
            .unwrap();
        app.selected_mut().transcript.settings.hub.backup.pending = true;
        app.backup_reply(
            owner,
            Reply::Staged(
                PortableBackup {
                    format_version: 1,
                    exported_at: 1,
                    data: PortableData::Transcripts(vec![]),
                    sha256: String::new(),
                    exclusions: vec![],
                },
                vec![("test-bot".into(), "Research".into())],
            ),
        );
        capture(&mut app, "settings-backup-choose-bot");
        app.selected_mut().transcript.settings.hub.set_modal(None);

        let owner = app
            .sessions
            .capture_request(tab, RequestKind::Mutation)
            .unwrap();
        app.selected_mut().transcript.settings.hub.backup.pending = true;
        app.backup_reply(owner, Reply::Preview(Ok(plan())));
        assert!(!screen(&mut app, 80, 24).contains(PREVIEW_ERROR));
        assert!(app
            .selected()
            .transcript
            .settings
            .hub
            .backup
            .apply()
            .is_none());
        capture(&mut app, "settings-backup-plan");
        app.backup_activate(Id::ImportCollision(0)).unwrap();
        assert!(screen(&mut app, 80, 24).contains("Keep both"));
        capture(&mut app, "settings-backup-collision");
        app.selected_mut().transcript.settings.hub.set_modal(None);
        app.backup_choose(Id::ImportCollision(0), "skip".into())
            .unwrap();
        app.backup_choose(Id::ImportCollision(1), "keep".into())
            .unwrap();
        let request = app
            .selected()
            .transcript
            .settings
            .hub
            .backup
            .apply()
            .unwrap();
        assert_eq!(request.decisions[0].key, plan().collisions[0].key);
        assert_eq!(request.decisions[0].choice, ImportChoice::Skip);
        assert_eq!(request.decisions[1].choice, ImportChoice::KeepBoth);

        let owner = app
            .sessions
            .capture_request(tab, RequestKind::Mutation)
            .unwrap();
        app.selected_mut().transcript.settings.hub.backup.pending = true;
        app.backup_choose(Id::ImportCollision(0), "keep".into())
            .unwrap();
        let state = &app.selected().transcript.settings.hub.backup;
        assert!(state.apply().is_none());
        assert_eq!(state.decisions[0].choice, ImportChoice::Skip);
        assert!(state
            .rows()
            .iter()
            .filter(|r| r.selectable())
            .all(|r| !r.enabled));
        capture(&mut app, "settings-backup-importing");
        app.backup_reply(
            owner,
            Reply::Apply(request.clone(), Err(ClientError::Offline)),
        );
        let state = &app.selected().transcript.settings.hub.backup;
        let check = state.apply().unwrap();
        assert_eq!(
            check,
            ApplyImportRequest {
                observe_only: true,
                ..request
            }
        );
        assert!(screen(&mut app, 80, 24).contains(IMPORT_ERROR));
        capture(&mut app, "settings-backup-unknown");

        app.backup_activate(Id::ImportApply).unwrap();
        assert!(screen(&mut app, 80, 24).contains(CHECK_ERROR));
        capture(&mut app, "settings-backup-check-error");
        let owner = app
            .sessions
            .capture_request(tab, RequestKind::Mutation)
            .unwrap();
        app.selected_mut().transcript.settings.hub.backup.pending = true;
        app.backup_reply(
            owner,
            Reply::Apply(
                check.clone(),
                Ok(Some(ImportResult {
                    preview_id: check.preview_id.clone(),
                    expected_revision: check.expected_revision,
                    decisions: check.decisions.clone(),
                    outcome: MaintenanceOutcome::Applied,
                    new_chat_ids: vec![],
                    imported_agent_ids: vec!["profile-copy".into()],
                    verified: true,
                })),
            ),
        );
        assert!(screen(&mut app, 80, 24).contains("Imported 1 agent"));
        capture(&mut app, "settings-backup-result");
    }
}
