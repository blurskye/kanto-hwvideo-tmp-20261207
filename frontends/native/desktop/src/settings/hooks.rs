//! Hooks are revisioned definitions. Editing, importing and testing use the same calls as the web UI.

use super::layout::{
    add_row, card, change_failure, compact_row, empty, input_box, link_row, note, outline_button,
    row_icon, run, search_box, section_title, switch, tall_box,
};
use super::modal::render as modal;
use crate::composer::input::{InputEvent, TextInput};
use crate::dropdown;
use crate::icons::{CHECK, SEND, SET_HOOKS, TOOL_EDIT};
use crate::session::Session;
use crate::theme::{px, Theme};
use gpui::{
    div, prelude::*, AnyElement, ClickEvent, Context, Div, Entity, Render, SharedString, Task,
    Window,
};
use kanto_client::connection::ClientError;
use kanto_client::hooks::HooksConnection;
use kanto_contracts::hooks::*;
use std::{collections::BTreeMap, future::Future};

const EVENTS: [HookEventKind; 8] = HookEventKind::ALL;

/// Why Test is off for a command hook that isn't for one project.
const TRIED_IN_RUN: &str =
    "This hook runs in each run's project, so it can only be tried in a run.";

const EDIT_TOOLS: [(&str, &[&str]); 4] = [
    ("All tools", &[]),
    ("Write files", &["file_write"]),
    ("Patch files", &["file_patch"]),
    ("Write and patch files", &["file_write", "file_patch"]),
];

struct HookEditor {
    id: Option<String>,
    revision: i64,
    baseline: HookDraft,
    name: Entity<TextInput>,
    command: Entity<TextInput>,
    arguments: Entity<TextInput>,
    cwd: Entity<TextInput>,
    globs: Entity<TextInput>,
    /// "Command matches" on a Before a tool hook: the shell commands it runs before.
    commands: Entity<TextInput>,
    timeout: Entity<TextInput>,
    action_json: Entity<TextInput>,
    bot: Entity<TextInput>,
    destination: Entity<TextInput>,
    event: HookEventKind,
    tool_kinds: Vec<String>,
    scope: HookScope,
    required: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Menu {
    Event,
    Scope,
    Tools,
}

struct PendingTest {
    request: HookTestRequest,
    unknown: bool,
}

/// Tests with no confirmed outcome, kept by the workspace for one machine and account.
#[derive(Default)]
pub(crate) struct PendingHookTests(BTreeMap<String, PendingTest>);

impl PendingHookTests {
    fn record(&mut self, id: &str, operation_id: &str, state: HookInvocationState) -> bool {
        let Some(test) = self.0.get_mut(id) else {
            return false;
        };
        if test.request.operation_id != operation_id {
            return false;
        }
        match state {
            HookInvocationState::Pending | HookInvocationState::Running => false,
            HookInvocationState::Unknown => !std::mem::replace(&mut test.unknown, true),
            _ => {
                self.0.remove(id);
                true
            }
        }
    }

    fn clear(&mut self, id: &str, operation_id: &str) -> bool {
        if self
            .0
            .get(id)
            .is_some_and(|test| test.request.operation_id == operation_id)
        {
            self.0.remove(id);
            return true;
        }
        false
    }
}

pub struct HooksPage {
    session: Session,
    hooks: Vec<HookDefinition>,
    /// The projects (directory ID, name) and bots (ID, name) "Applies to" offers.
    projects: Vec<(String, String)>,
    bots: Vec<(String, String)>,
    places_read: Option<Task<()>>,
    query: Entity<TextInput>,
    import_text: Entity<TextInput>,
    editor: Option<HookEditor>,
    save_request: Option<HookSaveRequest>,
    changed_hook: Option<HookDefinition>,
    importing: bool,
    add_menu: bool,
    import_preview: Option<Vec<HookDraft>>,
    import_request: Option<HookImportRequest>,
    menu: Option<Menu>,
    activity: Option<HookActivityPage>,
    activity_read: Option<Task<()>>,
    activity_tab: bool,
    test_preview: Option<HookTestPreview>,
    test_requests: Entity<PendingHookTests>,
    confirming: bool,
    discard_confirming: bool,
    focus: gpui::FocusHandle,
    focus_pending: bool,
    loaded: bool,
    failed: bool,
    list_read: Option<Task<()>>,
    busy: bool,
    message: Option<String>,
}

impl HooksPage {
    pub(super) fn new(
        session: Session,
        test_requests: Entity<PendingHookTests>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&test_requests, |_, _, cx| cx.notify()).detach();
        let query = cx.new(|cx| TextInput::new(cx, "Search hooks", false, false));
        cx.observe(&query, |_, _, cx| cx.notify()).detach();
        let import_text =
            cx.new(|cx| TextInput::new(cx, "Hooks as JSON", true, false).faint_placeholder());
        cx.subscribe(
            &import_text,
            |page: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Changed) {
                    page.import_preview = None;
                    if std::mem::take(&mut page.discard_confirming) {
                        page.message = None;
                    }
                    cx.notify();
                }
            },
        )
        .detach();
        Self {
            session,
            hooks: Vec::new(),
            projects: Vec::new(),
            bots: Vec::new(),
            places_read: None,
            query,
            import_text,
            editor: None,
            save_request: None,
            changed_hook: None,
            importing: false,
            add_menu: false,
            import_preview: None,
            import_request: None,
            menu: None,
            activity: None,
            activity_read: None,
            activity_tab: false,
            test_preview: None,
            test_requests,
            confirming: false,
            discard_confirming: false,
            focus: cx.focus_handle(),
            focus_pending: false,
            loaded: false,
            failed: false,
            list_read: None,
            busy: false,
            message: None,
        }
    }

    pub fn on_open(&mut self, cx: &mut Context<Self>) {
        self.reload(cx);
        self.load_places(cx);
    }

    /// Reads the projects and bots a hook can apply to; a list that can't be read stays empty.
    fn load_places(&mut self, cx: &mut Context<Self>) {
        use kanto_client::{
            bots::BotConnection, conversations::ConversationConnection, projects::ProjectConnection,
        };
        let connection = self.session.connection.clone();
        let read = crate::net::spawn(cx, async move {
            futures_util::join!(
                connection.projects(),
                connection.list_projects(),
                connection.bots()
            )
        });
        self.places_read = Some(cx.spawn(async move |this, cx| {
            let (projects, titles, bots) = read.await;
            let _ = this.update(cx, |page, cx| {
                page.places_read = None;
                let titles = titles.unwrap_or_default();
                page.projects = projects
                    .unwrap_or_default()
                    .iter()
                    .map(|project| {
                        (
                            project.id.clone(),
                            super::schedules::project_name(project, &titles),
                        )
                    })
                    .collect();
                page.bots = bots
                    .unwrap_or_default()
                    .into_iter()
                    .map(|bot| (bot.id, bot.name))
                    .collect();
                page.default_project();
                cx.notify();
            });
        }));
    }

    /// A new hook that must be for one project (Needs you, or a command with secrets) starts
    /// on the first project instead of All projects.
    fn default_project(&mut self) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        if editor.id.is_none()
            && editor.needs_project()
            && !matches!(editor.scope, HookScope::Project { .. })
        {
            if let Some((id, _)) = self.projects.first() {
                editor.scope = HookScope::Project {
                    directory_id: id.clone(),
                };
            }
        }
    }

    /// "Applies to" as the mock lists it: All projects, each project, then each bot. A hook
    /// that must be for one project is offered only projects.
    fn scope_options(&self, needs_project: bool) -> Vec<(HookScope, String)> {
        let mut options = Vec::new();
        if !needs_project {
            options.push((HookScope::Machine, "All projects".to_owned()));
        }
        options.extend(self.projects.iter().map(|(id, name)| {
            (
                HookScope::Project {
                    directory_id: id.clone(),
                },
                name.clone(),
            )
        }));
        if !needs_project {
            options.extend(self.bots.iter().map(|(id, name)| {
                (
                    HookScope::Bot { bot_id: id.clone() },
                    format!("Bot · {name}"),
                )
            }));
        }
        options
    }

    fn scope_label(&self, scope: &HookScope) -> String {
        let named = |list: &[(String, String)], id: &str| {
            list.iter()
                .find(|(known, _)| known == id)
                .map_or_else(|| id.to_owned(), |(_, name)| name.clone())
        };
        match scope {
            HookScope::Machine => "All projects".to_owned(),
            HookScope::Project { directory_id } => named(&self.projects, directory_id),
            HookScope::Bot { bot_id } => format!("Bot · {}", named(&self.bots, bot_id)),
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.loaded = false;
        self.failed = false;
        let connection = self.session.connection.clone();
        let read = crate::net::spawn(cx, async move { connection.hooks().await });
        self.list_read = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |page, cx| {
                page.list_read = None;
                match result {
                    Ok(hooks) => {
                        page.hooks = hooks;
                        page.loaded = true;
                    }
                    Err(_) => page.failed = true,
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn list_status(&self, cx: &mut Context<Self>, theme: Theme) -> Div {
        let status = div().flex().items_center().gap(px(8.));
        if self.failed {
            status.child(note("Couldn't load hooks.", theme)).child(
                outline_button("hooks-retry", "Reload", theme)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.reload(cx))),
            )
        } else {
            status.child(crate::motion::loading("Loading", theme))
        }
    }

    fn perform<F>(&mut self, cx: &mut Context<Self>, action: &'static str, work: F)
    where
        F: Future<Output = Result<(), ClientError>> + Send + 'static,
    {
        if self.busy {
            return;
        }
        self.busy = true;
        self.message = None;
        self.confirming = false;
        run(
            cx,
            async move { work.await.map_err(change_failure) },
            move |page, result, cx| {
                page.busy = false;
                match result {
                    Ok(()) => {
                        if action == "remove the hook" {
                            page.clear_editor();
                        }
                        page.reload(cx);
                    }
                    Err(error) => crate::toast::show(format!("Couldn't {action}: {error}"), cx),
                }
                cx.notify();
            },
        );
    }

    fn set_enabled(&mut self, index: usize, enabled: bool, cx: &mut Context<Self>) {
        if !self.loaded {
            return;
        }
        let Some(hook) = self.hooks.get(index) else {
            return;
        };
        let (id, expected_revision) = (hook.id.clone(), hook.revision);
        let connection = self.session.connection.clone();
        self.perform(cx, "change the hook", async move {
            let mutation_id = connection.hook_identity().await?;
            connection
                .enable_hook(HookEnableRequest {
                    id,
                    expected_revision,
                    mutation_id,
                    enabled,
                })
                .await
                .map(|_| ())
        });
    }

    fn open(&mut self, index: Option<usize>, template: usize, cx: &mut Context<Self>) {
        if !self.loaded || self.busy || self.editor.is_some() || self.importing {
            return;
        }
        let saved = match index {
            Some(index) => {
                let Some(hook) = self.hooks.get(index) else {
                    return;
                };
                Some(hook.clone())
            }
            None => None,
        };
        self.open_editor(saved, template, cx);
    }

    fn open_editor(
        &mut self,
        saved: Option<HookDefinition>,
        template: usize,
        cx: &mut Context<Self>,
    ) {
        self.clear_editor();
        let draft = saved
            .as_ref()
            .map(|hook| hook.draft.clone())
            .unwrap_or_else(|| new_draft(template, 0));
        self.editor = Some(HookEditor::new(
            saved.as_ref().map(|hook| hook.id.clone()),
            saved.as_ref().map_or(0, |hook| hook.revision),
            draft,
            cx,
        ));
        self.default_project();
        self.focus_pending = true;
        cx.notify();
    }

    fn clear_editor(&mut self) {
        self.editor = None;
        self.save_request = None;
        self.changed_hook = None;
        self.menu = None;
        self.activity = None;
        self.activity_read = None;
        self.activity_tab = false;
        self.test_preview = None;
        self.confirming = false;
        self.discard_confirming = false;
        self.message = None;
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let dirty = self.import_request.is_some()
            || self.save_request.is_some()
            || self.editor.as_ref().is_some_and(|editor| {
                editor.id.is_none() || !editor.value(cx).is_ok_and(|draft| draft == editor.baseline)
            })
            || (self.importing && !self.import_text.read(cx).text().is_empty());
        if dirty && !self.discard_confirming {
            self.discard_confirming = true;
            self.message = Some(
                if self.save_request.is_some() || self.import_request.is_some() {
                    "This change may already be saved. Choose Discard to close."
                } else {
                    "Discard hook edits? Your changes are lost. Choose Discard to close."
                }
                .into(),
            );
        } else {
            self.clear_editor();
            if self.importing {
                self.import_text
                    .update(cx, |input, cx| input.set_text("", cx));
                self.importing = false;
                self.import_preview = None;
                self.import_request = None;
            }
        }
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if let Some(request) = self.save_request.clone() {
            self.submit_save(request, cx);
            return;
        }
        let Some(editor) = &self.editor else {
            return;
        };
        let mut draft = match editor.value(cx) {
            Ok(draft) => draft,
            Err(error) => {
                self.message = Some(error);
                cx.notify();
                return;
            }
        };
        let id = editor.id.clone();
        if id.is_none() {
            if !self.loaded {
                return;
            }
            draft.order = self.hooks.iter().map(|h| h.draft.order).max().unwrap_or(-1) + 1;
        }
        let mut expected_revision = editor.revision;
        if let Some(current) = &self.changed_hook {
            draft.order = current.draft.order;
            expected_revision = current.revision;
        }
        let connection = self.session.connection.clone();
        self.busy = true;
        self.message = None;
        run_hook(
            cx,
            async move {
                let id = match id {
                    Some(id) => id,
                    None => connection.hook_identity().await?,
                };
                Ok(HookSaveRequest {
                    id,
                    expected_revision,
                    mutation_id: connection.hook_identity().await?,
                    draft,
                })
            },
            |page, result, cx| match result {
                Ok(request) => page.submit_save(request, cx),
                Err(error) => page.request_failed("save the hook", error, cx),
            },
        );
    }

    fn submit_save(&mut self, request: HookSaveRequest, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        self.busy = true;
        self.message = None;
        self.save_request = Some(request.clone());
        run_hook(
            cx,
            async move {
                let id = request.id.clone();
                let revision = request.expected_revision;
                let result = connection.save_hook(request).await;
                let current = if result == Err(ClientError::Conflict) && revision > 0 {
                    connection.hooks().await.ok().and_then(|hooks| {
                        hooks
                            .into_iter()
                            .find(|hook| hook.id == id && hook.revision != revision)
                    })
                } else {
                    None
                };
                (result, current)
            },
            |page, (result, current), cx| {
                page.busy = false;
                match result {
                    Ok(saved) => {
                        page.save_request = None;
                        page.changed_hook = None;
                        // Preserve text typed while the save was in flight.
                        if page.editor.as_ref().is_some_and(|editor| {
                            editor.value(cx).is_ok_and(|mut draft| {
                                draft.order = saved.draft.order;
                                draft == saved.draft
                            })
                        }) {
                            page.clear_editor();
                        } else if let Some(editor) = &mut page.editor {
                            editor.id = Some(saved.id);
                            editor.revision = saved.revision;
                            editor.baseline = saved.draft;
                        }
                        page.reload(cx);
                    }
                    Err(error) if !hook_request_refused(&error) => {
                        crate::toast::show(
                            "Couldn't confirm the previous save. Retry it first.",
                            cx,
                        );
                    }
                    Err(error) => {
                        page.save_request = None;
                        if let Some(current) = current {
                            page.changed_hook = Some(current);
                            page.activity_tab = false;
                            page.activity_read = None;
                            page.test_preview = None;
                        }
                        if error == ClientError::Conflict {
                            crate::toast::show("Couldn't save the hook. Your edits were kept.", cx);
                        } else {
                            page.request_failed("save the hook", error, cx);
                        }
                    }
                }
                cx.notify();
            },
        );
    }

    fn request_failed(&mut self, action: &str, error: ClientError, cx: &mut Context<Self>) {
        self.busy = false;
        crate::toast::show(format!("Couldn't {action}: {}", change_failure(error)), cx);
        cx.notify();
    }

    fn move_hook(&mut self, index: usize, by: isize, cx: &mut Context<Self>) {
        if !self.loaded || self.busy || index >= self.hooks.len() {
            return;
        }
        let target = index as isize + by;
        if target < 0 || target as usize >= self.hooks.len() {
            return;
        }
        let mut hooks = self.hooks.clone();
        hooks.swap(index, target as usize);
        let connection = self.session.connection.clone();
        self.perform(cx, "move the hook", async move {
            for (order, hook) in hooks.into_iter().enumerate() {
                if hook.draft.order == order as i32 {
                    continue;
                }
                let mut draft = hook.draft;
                draft.order = order as i32;
                let mutation_id = connection.hook_identity().await?;
                connection
                    .save_hook(HookSaveRequest {
                        id: hook.id,
                        expected_revision: hook.revision,
                        mutation_id,
                        draft,
                    })
                    .await?;
            }
            Ok(())
        });
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(editor) = &self.editor else {
            return;
        };
        let Some(id) = editor.id.clone() else {
            return;
        };
        let expected_revision = editor.revision;
        if !self.confirming {
            self.confirming = true;
            cx.notify();
            return;
        }
        let connection = self.session.connection.clone();
        self.perform(cx, "remove the hook", async move {
            let mutation_id = connection.hook_identity().await?;
            connection
                .delete_hook(HookDeleteRequest {
                    id,
                    expected_revision,
                    mutation_id,
                    confirmed: true,
                })
                .await
        });
    }

    fn review_import(&mut self, cx: &mut Context<Self>) {
        match parse_import(self.import_text.read(cx).text()) {
            Ok(definitions) => {
                self.import_preview = Some(definitions);
                self.message = None;
            }
            Err(error) => {
                self.import_preview = None;
                self.message = Some(error);
            }
        }
        cx.notify();
    }

    fn import(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if let Some(request) = self.import_request.clone() {
            self.submit_import(request, cx);
            return;
        }
        let Some(drafts) = &self.import_preview else {
            return;
        };
        if parse_import(self.import_text.read(cx).text()).as_ref() != Ok(drafts) {
            self.review_import(cx);
            return;
        }
        let drafts = drafts.clone();
        let connection = self.session.connection.clone();
        self.busy = true;
        self.message = None;
        run_hook(
            cx,
            async move {
                let mut definitions = Vec::with_capacity(drafts.len());
                for draft in drafts {
                    definitions.push(HookSaveRequest {
                        id: connection.hook_identity().await?,
                        expected_revision: 0,
                        mutation_id: connection.hook_identity().await?,
                        draft,
                    });
                }
                Ok(HookImportRequest { definitions })
            },
            |page, result, cx| match result {
                Ok(request) => page.submit_import(request, cx),
                Err(error) => page.request_failed("import hooks", error, cx),
            },
        );
    }

    fn submit_import(&mut self, request: HookImportRequest, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        self.busy = true;
        self.message = None;
        self.import_request = Some(request.clone());
        run_hook(
            cx,
            async move { connection.import_hooks(request).await },
            |page, result, cx| {
                page.busy = false;
                match result {
                    Ok(_) => {
                        let unchanged = page.import_request.take().is_some_and(|request| {
                            parse_import(page.import_text.read(cx).text()).is_ok_and(|drafts| {
                                drafts
                                    .iter()
                                    .eq(request.definitions.iter().map(|r| &r.draft))
                            })
                        });
                        if unchanged {
                            page.importing = false;
                            page.import_text
                                .update(cx, |input, cx| input.set_text("", cx));
                        }
                        page.import_preview = None;
                        page.reload(cx);
                    }
                    Err(error) if !hook_request_refused(&error) => {
                        crate::toast::show(
                            "Couldn't confirm the previous import. Retry it first.",
                            cx,
                        );
                    }
                    Err(error) => {
                        page.import_request = None;
                        page.request_failed("import hooks", error, cx);
                    }
                }
                cx.notify();
            },
        );
    }

    fn load_activity(&mut self, more: bool, cx: &mut Context<Self>) {
        let Some(id) = self.editor.as_ref().and_then(|editor| editor.id.clone()) else {
            return;
        };
        let before_sequence = if more {
            if self.activity_read.is_some() {
                return;
            }
            let Some(cursor) = self.activity.as_ref().and_then(|page| page.next_before) else {
                return;
            };
            Some(cursor)
        } else {
            None
        };
        let connection = self.session.connection.clone();
        let hook_id = Some(id.clone());
        let read = crate::net::spawn(cx, async move {
            connection
                .hook_activity(HookActivityRequest {
                    hook_id,
                    before_sequence,
                    limit: 20,
                })
                .await
        });
        self.activity_read = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            this.update(cx, |page, cx| {
                page.activity_read = None;
                match result {
                    Ok(mut activity) => {
                        page.test_requests.update(cx, |tests, cx| {
                            for entry in &activity.invocations {
                                if entry.is_test && tests.record(&id, &entry.event_id, entry.state)
                                {
                                    cx.notify();
                                }
                            }
                        });
                        if more {
                            if let Some(previous) = page.activity.take() {
                                let mut rows = previous.invocations;
                                rows.append(&mut activity.invocations);
                                activity.invocations = rows;
                            }
                        }
                        page.activity = Some(activity);
                    }
                    Err(error) => {
                        page.message = Some(format!("Couldn't load activity: {error}"));
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn test(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(editor) = &self.editor else {
            return;
        };
        let Some(id) = editor.id.clone() else {
            return;
        };
        if let Some(test) = self.test_requests.read(cx).0.get(&id) {
            if !test.unknown {
                let request = test.request.clone();
                self.submit_test(request, cx);
            }
            return;
        }
        if !editor.value(cx).is_ok_and(|draft| draft == editor.baseline) {
            self.message = Some("Save your edits before testing.".into());
            cx.notify();
            return;
        }
        let expected_revision = editor.revision;
        let connection = self.session.connection.clone();
        self.message = None;
        if let Some(preview) = self.test_preview.take() {
            if !preview.support.available {
                cx.notify();
                return;
            }
            self.busy = true;
            run_hook(
                cx,
                async move {
                    Ok(HookTestRequest {
                        id,
                        expected_revision,
                        operation_id: connection.hook_identity().await?,
                        confirmed_effects: true,
                    })
                },
                |page, result, cx| match result {
                    Ok(request) => page.submit_test(request, cx),
                    Err(error) => page.request_failed("test the hook", error, cx),
                },
            );
        } else {
            self.busy = true;
            run(
                cx,
                async move {
                    connection
                        .preview_hook_test(id, expected_revision)
                        .await
                        .map_err(change_failure)
                },
                |page, result, cx| {
                    page.busy = false;
                    match result {
                        Ok(preview) => page.test_preview = Some(preview),
                        Err(error) => {
                            crate::toast::show(format!("Couldn't preview this test: {error}"), cx)
                        }
                    }
                    cx.notify();
                },
            );
        }
        cx.notify();
    }

    fn submit_test(&mut self, request: HookTestRequest, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        let id = request.id.clone();
        let operation_id = request.operation_id.clone();
        let allowed = self.test_requests.update(cx, |tests, cx| {
            if let Some(test) = tests.0.get(&id) {
                return !test.unknown && test.request.operation_id == operation_id;
            }
            tests.0.insert(
                id.clone(),
                PendingTest {
                    request: request.clone(),
                    unknown: false,
                },
            );
            cx.notify();
            true
        });
        self.busy = allowed;
        self.message = None;
        if !allowed {
            cx.notify();
            return;
        }
        let tests = self.test_requests.clone();
        let pending = crate::net::spawn(cx, async move { connection.test_hook(request).await });
        cx.spawn(async move |this, cx| {
            let result = pending.await;
            let refused = result == Err(ClientError::Conflict);
            // Apply the reply even if Settings has been closed or recreated.
            let _ = tests.update(cx, |tests, cx| {
                let changed = match &result {
                    Ok(view) => view
                        .invocations
                        .iter()
                        .find(|entry| {
                            entry.is_test && entry.hook_id == id && entry.event_id == operation_id
                        })
                        .is_some_and(|entry| tests.record(&id, &operation_id, entry.state)),
                    Err(_) => refused && tests.clear(&id, &operation_id),
                };
                if changed {
                    cx.notify();
                }
            });
            let _ = this.update(cx, |page, cx| {
                page.busy = false;
                if let Err(error) = result {
                    if refused {
                        page.request_failed("test the hook", error, cx);
                    }
                }
                if page.activity_tab {
                    page.load_activity(false, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn choice(&self, menu: Menu, label: &str, cx: &mut Context<Self>, theme: Theme) -> AnyElement {
        let trigger = outline_button(
            match menu {
                Menu::Event => "hook-event",
                Menu::Scope => "hook-scope",
                Menu::Tools => "hook-tools",
            },
            &format!("{label}  ⌄"),
            theme,
        )
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            if !this.busy {
                this.menu = if this.menu == Some(menu) {
                    None
                } else {
                    Some(menu)
                };
                cx.notify();
            }
        }));
        let mut options = dropdown::surface(theme).min_w(px(220.));
        if self.menu == Some(menu) {
            let scopes = self.scope_options(
                self.editor
                    .as_ref()
                    .is_some_and(|editor| editor.needs_project()),
            );
            let labels: Vec<String> = match menu {
                Menu::Event => EVENTS
                    .iter()
                    .map(|event| event_label(*event).to_owned())
                    .collect(),
                Menu::Scope => scopes.iter().map(|(_, label)| label.clone()).collect(),
                Menu::Tools => EDIT_TOOLS
                    .iter()
                    .map(|&(label, _)| label.to_owned())
                    .collect(),
            };
            for (index, label) in labels.into_iter().enumerate() {
                let scope = scopes.get(index).map(|(scope, _)| scope.clone());
                options = options.child(
                    outline_button(("hook-choice", index), &label, theme)
                        .border_0()
                        .justify_start()
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if let Some(editor) = &mut this.editor {
                                match menu {
                                    Menu::Event => {
                                        editor.event = EVENTS[index];
                                        if !editor.event.is_gate() {
                                            editor.required = false;
                                        }
                                    }
                                    Menu::Scope => {
                                        if let Some(scope) = scope.clone() {
                                            editor.scope = scope;
                                        }
                                    }
                                    Menu::Tools => {
                                        editor.tool_kinds = EDIT_TOOLS[index]
                                            .1
                                            .iter()
                                            .map(|tool| (*tool).to_owned())
                                            .collect();
                                    }
                                }
                            }
                            if menu == Menu::Event {
                                this.default_project();
                            }
                            this.menu = None;
                            this.test_preview = None;
                            cx.notify();
                        })),
                );
            }
        }
        let mut choice = div().flex().flex_col().gap(px(4.)).child(trigger);
        if self.menu == Some(menu) {
            choice = choice.child(options);
        }
        choice.into_any_element()
    }

    fn editor_dialog(&self, window: &Window, cx: &mut Context<Self>, theme: Theme) -> AnyElement {
        let editor = self.editor.as_ref().unwrap();
        let mut body = div().flex().flex_col().gap(px(12.));
        if editor.id.is_some() {
            body = body.child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        outline_button("hook-setup", "Setup", theme).on_click(cx.listener(
                            |this, _: &ClickEvent, _, cx| {
                                this.activity_tab = false;
                                this.activity_read = None;
                                cx.notify();
                            },
                        )),
                    )
                    .child(outline_button("hook-activity", "Activity", theme).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.activity_tab = true;
                            this.load_activity(false, cx);
                            cx.notify();
                        }),
                    )),
            );
        }
        if self.activity_tab {
            let pending = editor
                .id
                .as_ref()
                .and_then(|id| self.test_requests.read(cx).0.get(id));
            if let Some(test) = pending.filter(|test| test.unknown) {
                let id = test.request.id.clone();
                let operation_id = test.request.operation_id.clone();
                body = body
                    .child(note(
                        "Test outcome unknown. Check what it may have changed before testing again.",
                        theme,
                    ))
                    .child(
                        outline_button("hook-test-acknowledge", "Acknowledge outcome", theme)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if !this.busy {
                                    this.test_requests.update(cx, |tests, cx| {
                                        if tests.clear(&id, &operation_id) {
                                            cx.notify();
                                        }
                                    });
                                    this.test_preview = None;
                                    cx.notify();
                                }
                            })),
                    );
            } else {
                let tried_in_run = editor.baseline.action.command().is_some()
                    && !matches!(editor.baseline.scope, HookScope::Project { .. });
                let test = outline_button(
                    "hook-test",
                    if pending.is_some() {
                        "Retry test"
                    } else if self.test_preview.is_some() {
                        "Confirm test"
                    } else {
                        "Test"
                    },
                    theme,
                );
                body = body.child(if tried_in_run && pending.is_none() {
                    test.opacity(0.45)
                        .cursor_default()
                        .tooltip(crate::tooltip::text(TRIED_IN_RUN))
                } else {
                    test.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.test(cx)))
                });
                if pending.is_some() && !self.busy {
                    body = body.child(note("Check Activity or retry the same test.", theme));
                }
            }
            if let Some(preview) = &self.test_preview {
                body = body
                    .child(note(preview.consequence.clone(), theme))
                    .child(note(preview.support.reason.clone(), theme));
            }
            let mut list = card(theme);
            match &self.activity {
                None => {}
                Some(activity) => {
                    if activity.invocations.is_empty() {
                        list = list.child(empty("Hasn't run yet", theme));
                    }
                    for entry in &activity.invocations {
                        list = list.child(compact_row(
                            entry.state.label(),
                            &entry.summary,
                            div(),
                            theme,
                        ));
                    }
                    if activity.next_before.is_some() {
                        list = list.child(
                            outline_button("hook-activity-more", "Show more", theme)
                                .when(self.activity_read.is_some(), |button| {
                                    button.opacity(0.45).cursor_default()
                                })
                                .when(self.activity_read.is_none(), |button| {
                                    button.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.load_activity(true, cx);
                                    }))
                                }),
                        );
                    }
                }
            }
            body = body.child(list);
        } else {
            body =
                body.child(field("Name", editor.name.clone(), false, theme))
                    .child(
                        div()
                            .flex()
                            .gap(px(12.))
                            .child(div().flex_1().child(note("When", theme)).child(self.choice(
                                Menu::Event,
                                event_label(editor.event),
                                cx,
                                theme,
                            )))
                            .child(div().flex_1().child(note("Applies to", theme)).child(
                                self.choice(
                                    Menu::Scope,
                                    &self.scope_label(&editor.scope),
                                    cx,
                                    theme,
                                ),
                            )),
                    );
            if matches!(
                editor.baseline.action,
                HookAction::Command { .. }
                    | HookAction::ManagedFormatter { .. }
                    | HookAction::Check {
                        check: HookCheck::Command { .. }
                    }
            ) {
                body = body
                    .child(note("Run a command", theme))
                    .child(field("Command", editor.command.clone(), false, theme))
                    .child(field(
                        "Arguments (JSON list)",
                        editor.arguments.clone(),
                        true,
                        theme,
                    ))
                    .child(field("Working directory", editor.cwd.clone(), false, theme));
            } else if matches!(
                editor.baseline.action,
                HookAction::ConnectorNotification { .. }
            ) {
                body = body
                    .child(field(
                        "Bot ID (not an agent profile)",
                        editor.bot.clone(),
                        false,
                        theme,
                    ))
                    .child(field(
                        "Allowed destination (source, conversation, thread, direct)",
                        editor.destination.clone(),
                        true,
                        theme,
                    ));
            } else {
                body = body.child(field(
                    "Action (typed JSON)",
                    editor.action_json.clone(),
                    true,
                    theme,
                ));
            }
            if matches!(editor.baseline.action, HookAction::ManagedFormatter { .. }) {
                body = body.child(note(
                    "The first formatter that changes the file wins.",
                    theme,
                ));
            }
            if editor.event == HookEventKind::BeforeTool {
                let label = EDIT_TOOLS
                    .iter()
                    .find(|&&(_, tools)| {
                        tools.len() == editor.tool_kinds.len()
                            && tools.iter().all(|tool| {
                                editor.tool_kinds.iter().any(|kind| kind.as_str() == *tool)
                            })
                    })
                    .map_or("Custom selection", |&(label, _)| label);
                body = body.child(note("Tools", theme)).child(self.choice(
                    Menu::Tools,
                    label,
                    cx,
                    theme,
                ));
            }
            if editor.event == HookEventKind::BeforeTool {
                body = body.child(field(
                    "Command matches",
                    editor.commands.clone(),
                    false,
                    theme,
                ));
            }
            if editor.event.supports_file_globs() || !editor.globs.read(cx).text().is_empty() {
                body = body.child(field(
                    "Files (optional, one pattern per line)",
                    editor.globs.clone(),
                    true,
                    theme,
                ));
            }
            let mut policy = card(theme);
            if editor.event.is_gate() {
                policy = policy.child(compact_row(
                    "Stop if this fails",
                    "",
                    switch("hook-required", editor.required, theme).on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            if !this.busy {
                                if let Some(editor) = &mut this.editor {
                                    editor.required = !editor.required;
                                }
                                cx.notify();
                            }
                        },
                    )),
                    theme,
                ));
            }
            body = body.child(
                policy.child(compact_row(
                    "Timeout",
                    "Seconds",
                    div()
                        .w(px(80.))
                        .child(input_box(editor.timeout.clone(), theme)),
                    theme,
                )),
            );
        }
        if !self.loaded {
            body = body.child(self.list_status(cx, theme));
        }
        if let Some(message) = &self.message {
            body = body.child(note(message.clone(), theme));
        }
        if let Some(current) = &self.changed_hook {
            body = body
                .child(note(
                    "This hook changed. Review the saved values before replacing them.",
                    theme,
                ))
                .child(changed_values(&editor.baseline, &current.draft, theme))
                .child(
                    outline_button("hook-use-saved", "Use saved version", theme).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            if !this.busy && this.save_request.is_none() {
                                if let Some(saved) = this.changed_hook.take() {
                                    this.open_editor(Some(saved), 0, cx);
                                    this.reload(cx);
                                }
                            }
                        }),
                    ),
                );
        }
        let mut footer = div().flex().items_center().justify_between().gap(px(8.));
        if editor.id.is_some() {
            footer = footer.child(
                outline_button(
                    "hook-remove",
                    if self.confirming {
                        "Confirm remove"
                    } else {
                        "Remove"
                    },
                    theme,
                )
                .text_color(theme.danger)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.delete(cx))),
            );
        }
        let can_save =
            !self.busy && (self.loaded || editor.id.is_some() || self.save_request.is_some());
        footer = footer.child(
            div()
                .flex()
                .gap(px(8.))
                .child(
                    outline_button(
                        "hook-cancel",
                        if self.discard_confirming {
                            "Discard"
                        } else {
                            "Cancel"
                        },
                        theme,
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close(cx))),
                )
                .child(
                    super::layout::outline_action(
                        "hook-save",
                        if !self.busy && self.save_request.is_some() {
                            "Retry save"
                        } else if self.changed_hook.is_some() {
                            "Replace saved hook"
                        } else if editor.id.is_some() {
                            "Save"
                        } else {
                            "Create"
                        },
                        self.busy,
                        theme,
                    )
                    .when(!can_save, |button| button.opacity(0.45).cursor_default())
                    .when(can_save, |button| {
                        button.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save(cx)))
                    }),
                ),
        );
        modal(
            if editor.id.is_some() {
                &editor.baseline.name
            } else {
                "New hook"
            },
            body,
            footer,
            theme,
            window,
            cx,
            Self::close,
        )
    }
}

impl HookEditor {
    fn new(
        id: Option<String>,
        revision: i64,
        draft: HookDraft,
        cx: &mut Context<HooksPage>,
    ) -> Self {
        let input = |text: &str, multiline: bool, cx: &mut Context<HooksPage>| {
            let field = cx.new(|cx| TextInput::new(cx, "", multiline, false).faint_placeholder());
            field.update(cx, |input, cx| input.set_text(text, cx));
            cx.observe(&field, |page, _, cx| {
                page.discard_confirming = false;
                page.test_preview = None;
                page.confirming = false;
                cx.notify();
            })
            .detach();
            field
        };
        let command = match &draft.action {
            HookAction::Command { command }
            | HookAction::ManagedFormatter { command }
            | HookAction::Check {
                check: HookCheck::Command { command },
            } => Some(command),
            _ => None,
        };
        Self {
            id,
            revision,
            name: input(&draft.name, false, cx),
            command: input(command.map_or("", |c| c.executable.as_str()), false, cx),
            arguments: input(
                &command.map_or_else(String::new, |c| {
                    serde_json::to_string(&c.arguments).expect("string arguments serialize")
                }),
                true,
                cx,
            ),
            cwd: input(command.map_or(".", |c| c.cwd.as_str()), false, cx),
            globs: input(&draft.filter.file_globs.join("\n"), true, cx),
            commands: {
                let commands = input(&draft.filter.command_patterns.join("\n"), false, cx);
                commands.update(cx, |input, cx| input.set_placeholder("git push*", cx));
                commands
            },
            timeout: input(&draft.timeout_seconds.to_string(), false, cx),
            action_json: input(
                &serde_json::to_string_pretty(&draft.action).unwrap(),
                true,
                cx,
            ),
            bot: input(
                match &draft.action {
                    HookAction::ConnectorNotification { bot_id, .. } => bot_id,
                    _ => "",
                },
                false,
                cx,
            ),
            destination: input(
                &match &draft.action {
                    HookAction::ConnectorNotification { destination, .. } => {
                        serde_json::to_string_pretty(destination).unwrap()
                    }
                    _ => String::new(),
                },
                true,
                cx,
            ),
            event: draft.event,
            tool_kinds: draft.filter.tool_kinds.clone(),
            scope: draft.scope.clone(),
            required: draft.failure_policy == HookFailurePolicy::Required,
            baseline: draft,
        }
    }

    /// Needs you hooks and commands with secrets must be for one project, or saving is refused.
    fn needs_project(&self) -> bool {
        self.event == HookEventKind::NeedsYou
            || self
                .baseline
                .action
                .command()
                .is_some_and(|command| !command.secrets.is_empty())
    }

    fn value(&self, cx: &gpui::App) -> Result<HookDraft, String> {
        let mut draft = self.baseline.clone();
        draft.name = self.name.read(cx).text().trim().to_owned();
        if draft.name.is_empty() {
            return Err("Add a name.".into());
        }
        draft.event = self.event;
        draft.scope = self.scope.clone();
        draft.timeout_seconds = self
            .timeout
            .read(cx)
            .text()
            .parse()
            .map_err(|_| "Timeout must be an integer in seconds.".to_owned())?;
        draft.failure_policy = if self.required && self.event.is_gate() {
            HookFailurePolicy::Required
        } else {
            HookFailurePolicy::Warn
        };
        if self.event.has_tool_filters() {
            draft.filter.tool_kinds.clone_from(&self.tool_kinds);
            draft.filter.file_globs = self
                .globs
                .read(cx)
                .text()
                .lines()
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect();
        } else {
            draft.filter.tool_kinds.clear();
            draft.filter.file_globs.clear();
        }
        draft.filter.command_patterns = if self.event == HookEventKind::BeforeTool {
            command_patterns(self.commands.read(cx).text())
        } else {
            Vec::new()
        };
        if self.event != HookEventKind::AfterTool {
            draft.filter.outcomes.clear();
        }
        match &mut draft.action {
            HookAction::Command { command }
            | HookAction::ManagedFormatter { command }
            | HookAction::Check {
                check: HookCheck::Command { command },
            } => {
                command.executable = self.command.read(cx).text().to_owned();
                let arguments = self.arguments.read(cx).text().trim();
                command.arguments = if arguments.is_empty() {
                    Vec::new()
                } else {
                    serde_json::from_str(arguments)
                        .map_err(|_| "Enter arguments as a JSON list of strings.".to_owned())?
                };
                command.cwd = self.cwd.read(cx).text().to_owned();
            }
            HookAction::ConnectorNotification {
                bot_id,
                destination,
            } => {
                *bot_id = self.bot.read(cx).text().to_owned();
                *destination =
                    serde_json::from_str(self.destination.read(cx).text()).map_err(|_| {
                        "Destination needs source_id, conversation_id, thread_id and direct."
                            .to_owned()
                    })?;
            }
            _ => {
                draft.action = serde_json::from_str(self.action_json.read(cx).text())
                    .map_err(|_| "Use a typed HookAction JSON object.".to_owned())?;
            }
        }
        Ok(draft)
    }
}

impl Render for HooksPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.focus);
        }
        let mut page = div()
            .id("hooks-settings")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .gap(px(24.))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && (this.editor.is_some() || this.importing) {
                    if this.menu.take().is_some() {
                        cx.notify();
                    } else {
                        this.close(cx);
                    }
                    cx.stop_propagation();
                }
            }));
        if self.loaded {
            page = page.child(self.hook_list(cx, theme));
        } else if self.editor.is_none() && !self.importing {
            page = page.child(self.list_status(cx, theme));
        }
        if self.editor.is_none() && !self.importing {
            if let Some(message) = &self.message {
                page = page.child(note(message.clone(), theme));
            }
        }
        if self.editor.is_some() {
            page = page.child(self.editor_dialog(window, cx, theme));
        }
        if self.importing {
            let mut body = div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(note("Imported hooks start off", theme))
                .child(field(
                    "Hooks as JSON",
                    self.import_text.clone(),
                    true,
                    theme,
                ));
            if let Some(preview) = &self.import_preview {
                for draft in preview {
                    body = body.child(compact_row(
                        &draft.name,
                        event_label(draft.event),
                        note("Off", theme),
                        theme,
                    ));
                }
            }
            if !self.loaded {
                body = body.child(self.list_status(cx, theme));
            }
            if let Some(message) = &self.message {
                body = body.child(note(message.clone(), theme));
            }
            let retrying = self.import_request.is_some();
            let previewing = self.import_preview.is_some();
            let footer = div()
                .flex()
                .justify_end()
                .gap(px(8.))
                .child(
                    outline_button(
                        "hooks-import-cancel",
                        if self.discard_confirming {
                            "Discard"
                        } else {
                            "Cancel"
                        },
                        theme,
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close(cx))),
                )
                .child(
                    outline_button(
                        "hooks-import-save",
                        if retrying {
                            "Retry import"
                        } else if previewing {
                            "Import"
                        } else {
                            "Preview"
                        },
                        theme,
                    )
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            if retrying || previewing {
                                this.import(cx);
                            } else {
                                this.review_import(cx);
                            }
                        },
                    )),
                );
            page = page.child(modal(
                "Import hooks",
                body,
                footer,
                theme,
                window,
                cx,
                Self::close,
            ));
        }
        page
    }
}

impl HooksPage {
    /// Import JSON from the Add hook menu: the same dialog the web opens.
    fn begin_import(&mut self, cx: &mut Context<Self>) {
        if self.loaded && !self.busy && self.editor.is_none() && !self.importing {
            self.importing = true;
            self.import_preview = None;
            self.discard_confirming = false;
            self.message = None;
            self.focus_pending = true;
            cx.notify();
        }
    }

    /// Like the mock: "Your hooks" with its count, a search once there are more than five, a
    /// row per hook (its trigger → what it runs, a switch and the chevron), and Add hook last,
    /// which offers the templates, a blank hook and Import JSON.
    fn hook_list(&self, cx: &mut Context<Self>, theme: Theme) -> Div {
        let mut page = div().flex().flex_col().gap(px(8.));
        let mut head = div()
            .flex()
            .items_center()
            .min_h(px(20.))
            .gap(px(8.))
            .child(section_title("Your hooks", theme));
        if !self.hooks.is_empty() {
            head = head.child(
                div()
                    .text_size(px(13.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.muted)
                    .child(self.hooks.len().to_string()),
            );
        }
        page = page.child(head);
        if self.hooks.len() > 5 {
            page = page.child(search_box(self.query.clone(), theme));
        }
        let mut list = card(theme);
        let query = self.query.read(cx).text().to_lowercase();
        let mut shown = 0;
        for (index, hook) in self.hooks.iter().enumerate() {
            let meta = format!(
                "{} → {}",
                trigger_label(&hook.draft),
                action_summary(&hook.draft.action)
            );
            if !format!("{} {meta}", hook.draft.name)
                .to_lowercase()
                .contains(&query)
            {
                continue;
            }
            let group = SharedString::from(format!("hook-row-{index}"));
            let mut controls = div().flex().items_center().gap(px(4.));
            if query.is_empty() {
                for (arrow, by, enabled) in [
                    (crate::icons::CHEVRON_UP, -1, index > 0),
                    (crate::icons::CHEVRON_DOWN, 1, index + 1 < self.hooks.len()),
                ] {
                    controls = controls.child(
                        div()
                            .opacity(0.)
                            .group_hover(group.clone(), |s| {
                                s.opacity(if enabled { 1. } else { 0.3 })
                            })
                            .child(
                                super::layout::icon_button(
                                    (if by < 0 { "hook-up" } else { "hook-down" }, index),
                                    arrow,
                                    "",
                                    theme,
                                )
                                .border_0()
                                .on_click(cx.listener(
                                    move |this, _: &ClickEvent, _, cx| {
                                        cx.stop_propagation();
                                        this.move_hook(index, by, cx)
                                    },
                                )),
                            ),
                    );
                }
            }
            let enabled = hook.enabled;
            controls = controls.child(switch(("hook-enabled", index), enabled, theme).on_click(
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.set_enabled(index, !enabled, cx)
                }),
            ));
            list = list.child(
                link_row(
                    ("hook-open", index),
                    row_icon(SET_HOOKS, theme).into_any_element(),
                    hook.draft.name.clone(),
                    meta,
                    Some(controls.into_any_element()),
                    false,
                    theme,
                )
                .group(group)
                .on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.open(Some(index), 0, cx)),
                ),
            );
            shown += 1;
        }
        if shown == 0 && !self.hooks.is_empty() {
            list = list.child(
                empty("No hooks match", theme)
                    .pl(px(40.))
                    .border_b_1()
                    .border_color(theme.line),
            );
        }
        let add = add_row("hooks-new", "Add hook", theme).on_click(cx.listener(
            |this, _: &ClickEvent, _, cx| {
                this.add_menu = !this.add_menu;
                cx.notify();
            },
        ));
        let menu = self.add_menu.then(|| {
            let mut menu = dropdown::surface(theme).min_w(px(260.));
            for (index, title, detail, glyph) in [
                (2, "Lint after edits", "Check changed files", TOOL_EDIT),
                (1, "Run tests before finishing", "Stop if tests fail", CHECK),
                (3, "Message me when a run ends", "To a connected chat", SEND),
                (0, "Blank hook", "", SET_HOOKS),
            ] {
                menu = menu.child(
                    dropdown::row(("hook-add", index), theme)
                        .child(dropdown::row_icon(glyph, theme))
                        .child(dropdown::label(
                            title,
                            (!detail.is_empty()).then(|| SharedString::from(detail)),
                            theme,
                        ))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.add_menu = false;
                            this.open(None, index, cx)
                        })),
                );
            }
            menu.child(
                dropdown::row("hook-add-import", theme)
                    .child(dropdown::row_icon(crate::icons::KIT_DOWNLOAD, theme))
                    .child(dropdown::label("Import JSON…", None, theme))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.add_menu = false;
                        this.begin_import(cx)
                    })),
            )
            .into_any_element()
        });
        list = list.child(dropdown::floating(
            add,
            menu,
            dropdown::Placement::Below { end: false },
            px(4.),
            cx.listener(|this, _, _, cx| {
                this.add_menu = false;
                cx.notify();
            }),
        ));
        page.child(list)
    }
}

/// What a hook does, short: the command it runs, or "Message".
/// A row's "→ what it runs": the command as typed, the program by its name (the mock's
/// "bun test"), not its full path.
fn action_summary(action: &HookAction) -> String {
    match action {
        HookAction::Command { command }
        | HookAction::ManagedFormatter { command }
        | HookAction::Check {
            check: HookCheck::Command { command },
        } => {
            let program = std::path::Path::new(&command.executable)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(&command.executable);
            std::iter::once(program)
                .chain(command.arguments.iter().map(String::as_str))
                .collect::<Vec<_>>()
                .join(" ")
        }
        HookAction::ConnectorNotification { .. } => "Message".to_owned(),
        _ => action_label(action).to_owned(),
    }
}

fn changed_values(baseline: &HookDraft, saved: &HookDraft, theme: Theme) -> Div {
    let mut changes = div().flex().flex_col().gap(px(6.));
    macro_rules! show {
        ($field:ident, $label:literal) => {
            if baseline.$field != saved.$field {
                let saved_value =
                    serde_json::to_string(&saved.$field).unwrap_or_else(|_| "Unavailable".into());
                changes = changes.child(note(format!("{}: {saved_value}", $label), theme));
            }
        };
    }
    show!(name, "Saved name");
    show!(event, "Saved event");
    show!(scope, "Saved scope");
    show!(filter, "Saved filters");
    show!(action, "Saved action");
    show!(timeout_seconds, "Saved timeout in seconds");
    show!(failure_policy, "Saved failure policy");
    show!(order, "Saved order");
    changes
}

fn run_hook<T: Send + 'static>(
    cx: &mut Context<HooksPage>,
    work: impl Future<Output = T> + Send + 'static,
    done: impl FnOnce(&mut HooksPage, T, &mut Context<HooksPage>) + 'static,
) {
    let pending = crate::net::spawn(cx, work);
    cx.spawn(async move |this, cx| {
        let result = pending.await;
        this.update(cx, |page, cx| done(page, result, cx)).ok();
    })
    .detach();
}

fn hook_request_refused(error: &ClientError) -> bool {
    matches!(
        error,
        ClientError::Conflict
            | ClientError::InvalidRequest
            | ClientError::Refused {
                status: 400 | 413 | 422,
                ..
            }
    )
}

/// The commands a Before a tool hook matches, one per line, as saved.
fn command_patterns(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

fn field(label: &str, input: Entity<TextInput>, multiline: bool, theme: Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(note(label.to_owned(), theme))
        .child(if multiline {
            tall_box(input, theme)
        } else {
            input_box(input, theme)
        })
}

fn event_label(event: HookEventKind) -> &'static str {
    match event {
        HookEventKind::BeforeTool => "Before a tool",
        HookEventKind::AfterFileEdit => "After a file edit",
        HookEventKind::BeforeSuccess => "Before finishing",
        HookEventKind::Finished => "When a run ends",
        HookEventKind::NeedsYou => "When something needs you",
        _ => event.label(),
    }
}
/// A row's trigger, in the mock's short words: the files an edit hook watches, or the event.
fn trigger_label(draft: &HookDraft) -> String {
    match draft.event {
        HookEventKind::AfterFileEdit if !draft.filter.file_globs.is_empty() => {
            format!("Edited {}", draft.filter.file_globs.join(", "))
        }
        HookEventKind::AfterFileEdit => "File edited".to_owned(),
        HookEventKind::BeforeTool if !draft.filter.command_patterns.is_empty() => {
            let patterns: Vec<&str> = draft
                .filter
                .command_patterns
                .iter()
                .map(|pattern| {
                    let pattern = pattern.trim();
                    match pattern.trim_end_matches('*').trim() {
                        "" => pattern,
                        stem => stem,
                    }
                })
                .collect();
            format!("Before {}", patterns.join(", "))
        }
        HookEventKind::BeforeSuccess => "Before finish".to_owned(),
        HookEventKind::Finished => "Run ends".to_owned(),
        HookEventKind::NeedsYou => "Needs you".to_owned(),
        event => event_label(event).to_owned(),
    }
}
fn action_label(action: &HookAction) -> &'static str {
    match action {
        HookAction::Command { .. } => "Run a command",
        HookAction::ConnectorNotification { .. } => "Send a message",
        _ => action.label(),
    }
}
fn new_draft(template: usize, order: i32) -> HookDraft {
    HookDraft {
        schema_version: HOOK_SCHEMA_VERSION,
        name: match template {
            1 => "Run tests before finishing",
            2 => "Lint after edits",
            3 => "Message me when a run ends",
            _ => "",
        }
        .into(),
        event: match template {
            2 => HookEventKind::AfterFileEdit,
            3 => HookEventKind::Finished,
            _ => HookEventKind::BeforeSuccess,
        },
        scope: HookScope::Machine,
        filter: HookFilter::default(),
        action: if template == 3 {
            HookAction::ConnectorNotification {
                bot_id: String::new(),
                destination: kanto_contracts::connectors::ExternalDestination {
                    source_id: String::new(),
                    conversation_id: String::new(),
                    thread_id: None,
                    direct: false,
                },
            }
        } else {
            HookAction::Command {
                command: HookCommand {
                    executable: String::new(),
                    arguments: Vec::new(),
                    cwd: ".".into(),
                    secrets: Vec::new(),
                },
            }
        },
        timeout_seconds: 30,
        failure_policy: if template == 2 || template == 3 {
            HookFailurePolicy::Warn
        } else {
            HookFailurePolicy::Required
        },
        order,
    }
}
fn parse_import(text: &str) -> Result<Vec<HookDraft>, String> {
    if text.len() > 1024 * 1024 {
        return Err("Hooks JSON is over 1 MiB.".into());
    }
    let drafts: Vec<HookDraft> = serde_json::from_str(text)
        .map_err(|_| "Paste a list of HookDraft definitions.".to_owned())?;
    if drafts.is_empty() || drafts.len() > 32 {
        return Err("Paste a list of 1–32 hooks.".into());
    }
    Ok(drafts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn empty_hooks_render_search_actions_and_templates(cx: &mut gpui::TestAppContext) {
        let page = cx.add_window(|_, cx| {
            let test_requests = cx.new(|_| PendingHookTests::default());
            let mut page = HooksPage::new(crate::settings::tests::session(), test_requests, cx);
            page.loaded = true;
            page
        });
        page.update(cx, |page, window, cx| {
            let _ = page.render(window, cx);
        })
        .unwrap();
    }

    #[gpui::test]
    fn needs_you_and_secret_hooks_apply_to_one_project(cx: &mut gpui::TestAppContext) {
        let page = cx.add_window(|_, cx| {
            let test_requests = cx.new(|_| PendingHookTests::default());
            let mut page = HooksPage::new(crate::settings::tests::session(), test_requests, cx);
            page.loaded = true;
            page.projects = vec![("dir-1".into(), "Kanto".into())];
            page.bots = vec![("bot-1".into(), "Scout".into())];
            page
        });
        page.update(cx, |page, _, cx| {
            let labels = |options: Vec<(HookScope, String)>| {
                options
                    .into_iter()
                    .map(|(_, label)| label)
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                labels(page.scope_options(false)),
                ["All projects", "Kanto", "Bot · Scout"]
            );
            assert_eq!(labels(page.scope_options(true)), ["Kanto"]);
            let kanto = HookScope::Project {
                directory_id: "dir-1".into(),
            };

            let mut draft = new_draft(0, 0);
            page.editor = Some(HookEditor::new(None, 0, draft.clone(), cx));
            page.default_project();
            assert_eq!(page.editor.as_ref().unwrap().scope, HookScope::Machine);

            draft.event = HookEventKind::NeedsYou;
            page.editor = Some(HookEditor::new(None, 0, draft.clone(), cx));
            page.default_project();
            assert_eq!(page.editor.as_ref().unwrap().scope, kanto);
            assert_eq!(page.scope_label(&kanto), "Kanto");

            draft.event = HookEventKind::BeforeSuccess;
            if let HookAction::Command { command } = &mut draft.action {
                command.secrets = vec![HookSecretBinding {
                    secret_id: "token".into(),
                    expected_revision: 1,
                    environment_name: "TOKEN".into(),
                }];
            }
            page.editor = Some(HookEditor::new(None, 0, draft.clone(), cx));
            page.default_project();
            assert_eq!(page.editor.as_ref().unwrap().scope, kanto);

            // A saved hook keeps what it was saved with until the owner picks a project.
            page.editor = Some(HookEditor::new(Some("h".into()), 1, draft, cx));
            page.default_project();
            assert_eq!(page.editor.as_ref().unwrap().scope, HookScope::Machine);
        })
        .unwrap();
    }

    #[test]
    fn a_command_hook_reads_before_the_command_it_matches() {
        let mut draft = new_draft(1, 0);
        draft.event = HookEventKind::BeforeTool;
        assert_eq!(trigger_label(&draft), "Before a tool");
        draft.filter.command_patterns = command_patterns(" git push*\n\n");
        assert_eq!(draft.filter.command_patterns, vec!["git push*".to_owned()]);
        assert_eq!(trigger_label(&draft), "Before git push");
        draft.filter.command_patterns = vec!["*".into()];
        assert_eq!(trigger_label(&draft), "Before *");
    }

    #[test]
    fn templates_keep_checks_required_only_before_finishing() {
        let test = new_draft(1, 3);
        assert_eq!(test.event, HookEventKind::BeforeSuccess);
        assert_eq!(test.failure_policy, HookFailurePolicy::Required);
        assert_eq!(test.order, 3);
        let lint = new_draft(2, 4);
        assert_eq!(lint.event, HookEventKind::AfterFileEdit);
        assert_eq!(lint.failure_policy, HookFailurePolicy::Warn);
        let notification = new_draft(3, 5);
        assert_eq!(notification.name, "Message me when a run ends");
        assert_eq!(notification.event, HookEventKind::Finished);
        assert_eq!(notification.failure_policy, HookFailurePolicy::Warn);
        assert!(matches!(
            notification.action,
            HookAction::ConnectorNotification { .. }
        ));
    }
    #[test]
    fn import_accepts_only_bounded_typed_definitions_and_preserves_command_arguments() {
        let mut draft = new_draft(1, 0);
        draft.name = "日本語".into();
        if let HookAction::Command { command } = &mut draft.action {
            command.arguments = vec!["a  b".into(), "".into(), "é\r\n".into()];
        }
        let json = serde_json::to_string(&vec![draft.clone()]).unwrap();
        assert_eq!(parse_import(&json).unwrap(), vec![draft]);
        assert!(parse_import("[]").is_err());
        assert!(parse_import("{}").is_err());
        assert!(parse_import(&serde_json::to_string(&vec![new_draft(0, 0); 33]).unwrap()).is_err());
    }
}
