//! Feature-owned retained models; a workspace owns this signal above its tabs.
use super::buffer::Buffer;
use crate::features::session::OwnerIdentity;
use crate::{features::draft::Edit, models::AppState};
#[cfg(test)]
use kanto_contracts::identity::SessionBinding;
use kanto_contracts::projects::{editor::FileTarget, language::DocumentVersion};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct EditorScope {
    pub binding: OwnerIdentity,
    pub chat_id: i64,
    /// Retained view identity, never backend request authority.
    pub retained_owner: Option<crate::features::chat_sessions::EditorOwner>,
    pub project_directory_id: String,
    /// A selected linked checkout, which this editor cannot address yet.
    pub checkout_id: Option<String>,
    /// The workspace Editor tab. Tabs share open files but each shows its own.
    pub view: u64,
    pub auth_epoch: Edit,
    pub runtime_epoch: Edit,
    pub chat_epoch: u64,
}
impl EditorScope {
    pub fn capture(state: &AppState) -> Option<Self> {
        Some(Self {
            binding: state
                .auth
                .owner_identity()
                .filter(|owner| owner.is_valid())?,
            chat_id: state.chat.selected_chat as i64,
            retained_owner: crate::features::chat_sessions::active_owner(state),
            project_directory_id: state.projects.selected_id.clone()?,
            checkout_id: state.chat.worktree.clone(),
            view: 0,
            auth_epoch: state.auth.selection_epoch.clone(),
            runtime_epoch: state.runtime.selection_epoch.clone(),
            chat_epoch: state.chat.attachment_epoch,
        })
    }
    pub fn current(&self, state: &AppState) -> bool {
        // There is no checkout-targeted editor API yet. Never read/write the
        // project root while displaying a different selected worktree.
        self.checkout_id.is_none()
            && state.chat.worktree.is_none()
            && self.retained_owner.is_some()
            && self.retained_owner == crate::features::chat_sessions::active_owner(state)
            && state.auth.owner_identity().as_ref() == Some(&self.binding)
            && self.auth_epoch == state.auth.selection_epoch
            && self.runtime_epoch == state.runtime.selection_epoch
            && self.chat_id == state.chat.selected_chat as i64
            && self.chat_epoch == state.chat.attachment_epoch
            && state.projects.selected_id.as_deref() == Some(&self.project_directory_id)
            && !state.chat.loading_chat
            && state.projects.pending.is_none()
    }
    /// The chat the editor's language servers serve. A project opened with no chat selected
    /// has none, so the language calls name no chat instead of a zero id.
    pub(super) fn language_chat(&self) -> Option<i64> {
        (self.chat_id > 0).then_some(self.chat_id)
    }
    pub(super) fn resource(&self) -> Resource {
        Resource {
            runtime: self.binding.runtime_id.clone(),
            principal: self.binding.principal_id.clone(),
            owner: self.retained_owner,
            chat_id: if self.retained_owner.is_some() {
                0
            } else {
                self.chat_id
            },
            directory: self.project_directory_id.clone(),
            checkout: self.checkout_id.clone(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Resource {
    runtime: String,
    principal: String,
    owner: Option<u64>,
    chat_id: i64,
    directory: String,
    checkout: Option<String>,
}
#[derive(Clone)]
pub(super) struct Document {
    pub resource: Resource,
    pub buffer: Buffer,
    pub language: super::language::LanguageState,
    pub custody: Option<super::custody::PendingExternalEditor>,
    pub pending_save: Option<Edit>,
    pub pending_inspect: Option<Edit>,
    pub observed: Option<kanto_contracts::projects::editor::FileSnapshot>,
    pub save_conflict: bool,
    /// Closed in the last Editor tab that showed it. It keeps its model, so
    /// reopening it keeps Undo and any edits.
    pub closed: bool,
}
#[derive(Clone)]
pub(super) struct Workspace {
    pub resource: Resource,
    pub view: u64,
    /// This Editor tab's open files, in tab order.
    pub open: Vec<usize>,
    pub selected: Option<usize>,
    pub pending_open: Option<Edit>,
    pub selection_epoch: Edit,
    pub explorer: super::explorer::Explorer,
}
#[derive(Clone)]
pub(super) struct Discard {
    pub scope: EditorScope,
    pub index: usize,
    pub revision: u64,
    pub path: String,
    /// Close the file once the discard succeeds.
    pub close: bool,
}
#[derive(Clone, Default)]
pub(crate) struct EditorStore {
    pub(super) documents: Vec<Document>,
    pub(super) workspaces: Vec<Workspace>,
    pub(super) discard: Option<Discard>,
    pub(super) custody_serial: u64,
}
impl EditorStore {
    /// Includes every retained model, even closed panes and inactive principals.
    pub(crate) fn blocks_retirement(&self) -> bool {
        self.discard.is_some()
            || self.documents.iter().any(|d| {
                d.buffer.dirty()
                    || d.buffer.composing()
                    || d.pending_save.is_some()
                    || d.pending_inspect.is_some()
                    || d.custody.is_some()
                    || d.language.sync_pending.is_some()
                    || (d.language.registry_pending.is_some() && !d.language.registry_waiting)
                    || d.language.lsp.is_some()
            })
            || self.workspaces.iter().any(|w| w.pending_open.is_some())
    }
    /// Explicit, revision-bound discard of ONE model. Removing the model would
    /// destroy its native receiver; restore its acknowledged checkpoint in place.
    pub(super) fn discard(&mut self, scope: &EditorScope, index: usize, revision: u64) -> bool {
        if !self.accepts(scope, index) {
            return false;
        }
        let document = &mut self.documents[index];
        if document.custody.is_some()
            || document.pending_save.is_some()
            || document.pending_inspect.is_some()
            || document.buffer.revision() != revision
            || document.buffer.composing()
        {
            return false;
        }
        document.buffer.discard(revision).is_ok()
    }
    #[cfg(test)]
    pub(crate) fn dirty_fixture(scope: &EditorScope) -> Self {
        use kanto_contracts::projects::editor::{FileRevision, FileSnapshot, FileTarget};
        let mut buffer = Buffer::open(FileSnapshot {
            target: FileTarget {
                project_directory_id: scope.project_directory_id.clone(),
                path: "a.rs".into(),
            },
            revision: FileRevision("ab".repeat(32)),
            content: "saved".into(),
        })
        .unwrap();
        buffer.insert(0, "dirty ").unwrap();
        let mut store = Self::default();
        store.documents.push(Document {
            resource: scope.resource(),
            buffer,
            language: Default::default(),
            pending_save: None,
            pending_inspect: None,
            observed: None,
            save_conflict: false,
            custody: None,
            closed: false,
        });
        store.reopen(scope, 0);
        store.workspace(scope).selected = Some(0);
        store
    }
    /// One Editor tab's file selection, path field and pending open.
    pub(super) fn view(&self, scope: &EditorScope) -> Option<&Workspace> {
        let resource = scope.resource();
        self.workspaces
            .iter()
            .find(|w| w.resource == resource && w.view == scope.view)
    }
    pub(super) fn workspace(&mut self, scope: &EditorScope) -> &mut Workspace {
        let resource = scope.resource();
        let index = self
            .workspaces
            .iter()
            .position(|w| w.resource == resource && w.view == scope.view)
            .unwrap_or_else(|| {
                self.workspaces.push(Workspace {
                    resource,
                    view: scope.view,
                    open: Vec::new(),
                    selected: None,
                    pending_open: None,
                    selection_epoch: Edit::default(),
                    explorer: Default::default(),
                });
                self.workspaces.len() - 1
            });
        &mut self.workspaces[index]
    }
    pub(super) fn selected(&self, scope: &EditorScope) -> Option<usize> {
        self.view(scope).and_then(|w| w.selected)
    }
    pub(super) fn view_mut(&mut self, scope: &EditorScope) -> Option<&mut Workspace> {
        let resource = scope.resource();
        self.workspaces
            .iter_mut()
            .find(|w| w.resource == resource && w.view == scope.view)
    }
    /// A closed Editor tab drops its view state in every project. Its files stay.
    pub(crate) fn forget_tab(&mut self, view: u64) {
        self.workspaces.retain(|w| w.view != view);
    }
    /// This Editor tab's open files, in tab order.
    pub(super) fn open_files(&self, scope: &EditorScope) -> Vec<usize> {
        self.view(scope)
            .map(|workspace| {
                workspace
                    .open
                    .iter()
                    .copied()
                    .filter(|&index| self.accepts(scope, index))
                    .collect()
            })
            .unwrap_or_default()
    }
    /// Closes a file tab in this Editor tab, which moves to the file before it.
    /// The model stays, so reopening it keeps Undo. Returns the server copy to
    /// close once no Editor tab shows the file, if it was acknowledged.
    pub(super) fn close_document(
        &mut self,
        scope: &EditorScope,
        index: usize,
    ) -> Option<DocumentVersion> {
        let workspace = self.workspace(scope);
        if let Some(position) = workspace.open.iter().position(|&i| i == index) {
            workspace.open.remove(position);
            if workspace.selected == Some(index) {
                workspace.selected = workspace
                    .open
                    .get(position.saturating_sub(1))
                    .or(workspace.open.first())
                    .copied();
                workspace.selection_epoch = Edit::default();
            }
        }
        if self.workspaces.iter().any(|w| w.open.contains(&index)) {
            return None;
        }
        let document = self.documents.get_mut(index)?;
        document.closed = true;
        document.language.forget()
    }
    /// Shows a file in this Editor tab, opening it again if it was closed. Its
    /// model, Undo and unsaved text are kept.
    pub(super) fn reopen(&mut self, scope: &EditorScope, index: usize) {
        if let Some(document) = self.documents.get_mut(index) {
            document.closed = false;
        }
        let workspace = self.workspace(scope);
        if !workspace.open.contains(&index) {
            workspace.open.push(index);
        }
    }
    /// The one open model for a file in this project, shared by every Editor tab.
    pub(super) fn index_of(&self, scope: &EditorScope, target: &FileTarget) -> Option<usize> {
        self.documents
            .iter()
            .position(|d| d.resource == scope.resource() && d.buffer.target == *target)
    }
    pub(super) fn accepts(&self, scope: &EditorScope, index: usize) -> bool {
        self.documents
            .get(index)
            .is_some_and(|d| d.resource == scope.resource())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_b_a_restores_models_but_does_not_adopt_an_old_scope_epoch() {
        let mut app = AppState::default();
        app.auth.binding = Some(SessionBinding {
            runtime_id: "ab".repeat(16),
            principal_id: "owner".into(),
            session_id: "cd".repeat(32),
        });
        app.projects.selected_id = Some("a".into());
        crate::features::chat_sessions::state::synchronize(&mut app);
        let a = EditorScope::capture(&app).unwrap();
        let mut store = EditorStore::default();
        store.workspace(&a).selected = Some(7);
        app.projects.selected_id = Some("b".into());
        app.chat.attachment_epoch += 1;
        let b = EditorScope::capture(&app).unwrap();
        assert!(store.workspace(&b).selected.is_none());
        app.projects.selected_id = Some("a".into());
        app.chat.attachment_epoch += 1;
        let returned = EditorScope::capture(&app).unwrap();
        assert_eq!(store.workspace(&returned).selected, Some(7));
        assert!(!a.current(&app));
        assert!(returned.current(&app));
        app.chat.worktree = Some("another-worktree".into());
        let checkout = EditorScope::capture(&app).unwrap();
        assert!(
            !returned.current(&app),
            "the old root scope is no longer usable"
        );
        assert!(
            !checkout.current(&app),
            "unsupported checkout cannot fall back to project root"
        );
        app.chat.worktree = None;
        app.auth.binding.as_mut().unwrap().principal_id = "other".into();
        let other = EditorScope::capture(&app).unwrap();
        assert!(store.workspace(&other).selected.is_none());
    }
    fn prepared() -> AppState {
        let mut app = AppState::default();
        app.auth.binding = Some(SessionBinding {
            runtime_id: "ab".repeat(16),
            principal_id: "owner".into(),
            session_id: "cd".repeat(32),
        });
        app.projects.selected_id = Some("project".into());
        crate::features::chat_sessions::state::synchronize(&mut app);
        app
    }
    #[test]
    fn first_admission_keeps_actual_dirty_model_undo_and_retires_only_parser_scope() {
        let mut app = prepared();
        let old = EditorScope::capture(&app).unwrap();
        let mut store = EditorStore::dirty_fixture(&old);
        let buffer = &mut store.documents[0].buffer;
        let revision = buffer.revision();
        let selection = kanto_frontend_shared::editor::Selection { anchor: 5, head: 1 };
        buffer.select(vec![selection]).unwrap();
        buffer.start_composition();
        buffer.update_composition("日".into());
        store.documents[0].language.activate(&old);
        let owner = old.retained_owner.unwrap();
        let ticket = Edit::default();
        app.chat.pending_submission = Some(ticket.clone());
        let retained = crate::features::run_view::RetainedSubmission {
            binding: app.auth.owner_identity(),
            chat_id: 0,
            project_directory_id: Some("project".into()),
            prompt: "submitted".into(),
            attachments: vec![],
        };
        let started = kanto_contracts::runs::StartedAgentRun {
            chat_id: 17,
            run_id: "matched-run".into(),
            title: "Accepted".into(),
        };
        assert!(crate::features::chat_sessions::state::record_admission(
            &mut app, owner, &ticket, &retained, &started
        ));
        assert!(crate::features::chat_sessions::state::materialize(
            &mut app, 0, 17, "Accepted"
        ));
        app.chat.pending_submission = None;
        assert!(crate::features::chat_sessions::state::matches_admission(
            &app,
            owner,
            &ticket,
            &old.binding,
            0,
            &started
        ));
        let fresh = EditorScope::capture(&app).unwrap();
        assert_eq!(old.resource(), fresh.resource());
        assert!(!old.current(&app));
        assert!(fresh.current(&app));
        assert_eq!(store.selected(&fresh), Some(0));
        assert_eq!(store.documents.len(), 1);
        let d = &mut store.documents[0];
        d.language.activate(&fresh);
        assert_eq!(d.buffer.source(), "dirty saved");
        assert_eq!(d.buffer.revision(), revision);
        assert!(d.buffer.dirty());
        assert_eq!(d.buffer.selections(), &[selection]);
        assert!(d.buffer.composing());
        assert_eq!(d.buffer.preedit(), "日");
        d.buffer.cancel_composition();
        assert!(d.buffer.can_undo());
        d.buffer.undo(d.buffer.revision()).unwrap();
        assert_eq!(d.buffer.source(), "saved");
        d.buffer.redo(d.buffer.revision()).unwrap();
        assert_eq!(d.buffer.source(), "dirty saved");
        crate::features::chat_sessions::state::activate(&mut app, 0).unwrap();
        assert!(
            app.projects.selected_id.is_none(),
            "new draft restores Project Auto"
        );
        assert!(
            EditorScope::capture(&app).is_none(),
            "Auto cannot inherit the old editor target"
        );
        app.projects.selected_id = Some("project".into());
        let empty = EditorScope::capture(&app).unwrap();
        assert_ne!(empty.resource(), old.resource());
        assert!(store.selected(&empty).is_none());
        // Neither a new project nor another authenticated principal can adopt it.
        app.projects.selected_id = Some("unrelated".into());
        assert!(!store.accepts(&EditorScope::capture(&app).unwrap(), 0));
    }
    #[test]
    fn editor_tabs_share_open_files_but_each_shows_its_own() {
        let app = prepared();
        let first = EditorScope::capture(&app).unwrap();
        let second = EditorScope {
            view: 1,
            ..first.clone()
        };
        let mut store = EditorStore::dirty_fixture(&first);
        assert_eq!(store.selected(&first), Some(0));
        assert_eq!(store.selected(&second), None);
        assert!(
            store.open_files(&second).is_empty(),
            "a new Editor tab opens no files"
        );
        assert!(store.accepts(&second, 0), "both tabs reach the same buffer");
        store.reopen(&second, 0);
        store.workspace(&second).selected = Some(0);
        assert_eq!(store.open_files(&second), vec![0]);
        store.forget_tab(second.view);
        assert!(store.view(&second).is_none());
        assert_eq!(store.selected(&first), Some(0));
        assert!(store.blocks_retirement(), "the unsaved buffer stays");
    }
    #[test]
    fn a_file_has_one_model_for_every_editor_tab() {
        let app = prepared();
        let first = EditorScope::capture(&app).unwrap();
        let store = EditorStore::dirty_fixture(&first);
        let second = EditorScope {
            view: 1,
            ..first.clone()
        };
        let target = |path: &str| FileTarget {
            project_directory_id: "project".into(),
            path: path.into(),
        };
        assert_eq!(store.index_of(&first, &target("a.rs")), Some(0));
        assert_eq!(store.index_of(&second, &target("a.rs")), Some(0));
        assert_eq!(store.index_of(&second, &target("b.rs")), None);
    }

    #[test]
    fn closing_a_file_keeps_its_model_and_moves_to_the_file_before_it() {
        use kanto_contracts::projects::editor::{FileRevision, FileSnapshot};
        let app = prepared();
        let scope = EditorScope::capture(&app).unwrap();
        let other = EditorScope {
            view: 1,
            ..scope.clone()
        };
        let document = |path: &str| Document {
            resource: scope.resource(),
            buffer: Buffer::open(FileSnapshot {
                target: FileTarget {
                    project_directory_id: "project".into(),
                    path: path.into(),
                },
                revision: FileRevision("ab".repeat(32)),
                content: "saved".into(),
            })
            .unwrap(),
            language: Default::default(),
            custody: None,
            pending_save: None,
            pending_inspect: None,
            observed: None,
            save_conflict: false,
            closed: false,
        };
        let mut store = EditorStore {
            documents: vec![document("a.rs"), document("b.rs"), document("c.rs")],
            ..Default::default()
        };
        for index in 0..3 {
            store.reopen(&scope, index);
        }
        store.reopen(&other, 1);
        store.workspace(&scope).selected = Some(1);
        store.workspace(&other).selected = Some(1);
        assert!(store.close_document(&scope, 1).is_none());
        assert!(
            !store.documents[1].closed,
            "the other Editor tab still shows it"
        );
        assert_eq!(store.open_files(&scope), vec![0, 2]);
        assert_eq!(
            store.selected(&scope),
            Some(0),
            "the file before it takes over"
        );
        assert_eq!(
            store.selected(&other),
            Some(1),
            "the other tab keeps its file"
        );
        store.close_document(&scope, 0);
        assert_eq!(
            store.selected(&scope),
            Some(2),
            "with none before, the first one left"
        );
        assert!(store.close_document(&other, 1).is_none());
        assert!(store.documents[1].closed);
        assert_eq!(store.selected(&other), None);
        let target = FileTarget {
            project_directory_id: "project".into(),
            path: "b.rs".into(),
        };
        assert_eq!(
            store.index_of(&scope, &target),
            Some(1),
            "the model is kept for reopening"
        );
        store.reopen(&scope, 1);
        assert!(!store.documents[1].closed);
        assert_eq!(store.open_files(&scope), vec![2, 1]);
    }

    #[test]
    fn one_model_save_acknowledgement_cannot_release_another_dirty_owner() {
        let mut app = prepared();
        let a = EditorScope::capture(&app).unwrap();
        let mut store = EditorStore::dirty_fixture(&a);
        crate::features::chat_sessions::state::activate(&mut app, 7).unwrap();
        app.projects.selected_id = Some("project".into());
        let b = EditorScope::capture(&app).unwrap();
        let mut other = EditorStore::dirty_fixture(&b);
        store.documents.append(&mut other.documents);
        let submitted = store.documents[0].buffer.save_ticket().unwrap();
        let file = kanto_contracts::projects::editor::FileSnapshot {
            target: submitted.request.target.clone(),
            revision: kanto_contracts::projects::editor::FileRevision("ef".repeat(32)),
            content: submitted.request.content.clone(),
        };
        assert!(store.documents[0].buffer.acknowledge(&submitted, &file));
        assert!(!store.documents[0].buffer.dirty());
        assert!(store.blocks_retirement());
        assert!(store.discard(&b, 1, 1));
        assert!(!store.blocks_retirement());
    }
    #[test]
    fn confirmed_discard_releases_only_one_owner_and_is_itself_undoable() {
        let mut app = prepared();
        let a = EditorScope::capture(&app).unwrap();
        let mut store = EditorStore::dirty_fixture(&a);
        crate::features::chat_sessions::state::activate(&mut app, 7).unwrap();
        app.projects.selected_id = Some("project".into());
        let b = EditorScope::capture(&app).unwrap();
        let mut other = EditorStore::dirty_fixture(&b);
        store.documents.append(&mut other.documents);
        assert!(store.blocks_retirement());
        assert!(
            !store.discard(&a, 0, 0),
            "changed revision refuses confirmation"
        );
        assert!(
            !store.discard(&b, 0, 1),
            "one owner's confirmation cannot address another model"
        );
        assert!(store.discard(&a, 0, 1));
        assert!(store.blocks_retirement());
        assert!(store.discard(&b, 1, 1));
        assert!(!store.blocks_retirement());
        let d = &mut store.documents[0];
        d.buffer.undo(d.buffer.revision()).unwrap();
        assert!(
            store.blocks_retirement(),
            "Undo of discard restores dirty guard"
        );
    }
}
