//! A local drag is just an intent. Only a root-owned, acknowledged operation edits
//! the shared list. Foreign drags, stale views and cancellation never mutate it.
use crate::{
    features::{conversations::state::SidebarChat, run_view},
    models::AppState,
};
use dioxus::prelude::*;
use kanto_client::{connection::ClientError, conversations::ConversationConnection};
use kanto_contracts::conversations::{browse::ChatPlacement, sessions::ChatProjectChange};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    Before(usize, Option<usize>),
    After(usize, Option<usize>),
    Project(Option<usize>),
}
#[derive(Clone)]
struct Drag {
    source: run_view::Source,
    chat: SidebarChat,
    revision: i64,
}
type RejectedOrder = Signal<
    Option<(
        crate::features::session::OwnerIdentity,
        crate::features::draft::Edit,
        i64,
    )>,
>;

#[derive(Clone, Copy)]
pub(crate) struct Organizer {
    app: Option<Signal<AppState>>,
    dragged: Signal<Option<Drag>>,
    over: Signal<Option<(Target, ScopeId)>>,
    rejected_order: RejectedOrder,
    pub targets: Signal<std::collections::HashMap<ScopeId, (Target, std::rc::Rc<MountedData>)>>,
}
pub(crate) fn provide() -> Organizer {
    let app = try_consume_context::<Signal<AppState>>();
    let dragged = use_signal(|| None::<Drag>);
    let over = use_signal(|| None::<(Target, ScopeId)>);
    let rejected_order = use_signal(|| None);
    let targets = use_signal(std::collections::HashMap::new);
    use_context_provider(|| Organizer {
        app,
        dragged,
        over,
        rejected_order,
        targets,
    })
}
impl Organizer {
    fn capture(self, id: usize, revision: i64) -> Option<Drag> {
        let app = self.app?;
        let state = app.peek();
        if state.chat.conversation_pending || state.projects.pending.is_some() {
            return None;
        }
        if self
            .rejected_order
            .peek()
            .as_ref()
            .is_some_and(|(owner, authority, rejected)| {
                revision <= *rejected
                    && state.auth.owner_identity().as_ref() == Some(owner)
                    && state.chat_sessions.authority == *authority
            })
        {
            return None;
        }
        Some(Drag {
            source: run_view::capture(app),
            chat: state.projects.chats.iter().find(|c| c.id == id)?.clone(),
            revision,
        })
    }
    pub fn begin(mut self, id: usize, revision: i64) -> bool {
        let Some(drag) = self.capture(id, revision) else {
            return false;
        };
        self.dragged.set(Some(drag));
        self.over.set(None);
        true
    }
    /// A vertical gesture changes order only, including in the mixed All list.
    /// Project moves remain an explicit drop onto a project target.
    pub fn place(self, anchor: usize, after: bool) {
        let Some(project) = self
            .dragged
            .peek()
            .as_ref()
            .map(|drag| drag.chat.project_id)
        else {
            return;
        };
        self.finish(if after {
            Target::After(anchor, project)
        } else {
            Target::Before(anchor, project)
        });
    }
    pub fn finish(mut self, target: Target) {
        let drag = self.dragged.write().take();
        self.over.set(None);
        if let Some(drag) = drag {
            submit(drag, target, Some(self.rejected_order));
        }
    }
    pub fn dragging(self) -> bool {
        self.dragged.read().is_some()
    }
    pub fn hovering(self, target: Target, surface: ScopeId) -> bool {
        *self.over.read() == Some((target, surface))
    }
    pub fn cancel(mut self) {
        self.dragged.set(None);
        self.over.set(None);
    }
    pub fn point(mut self, target: Option<(Target, ScopeId)>) {
        let target = target
            .filter(|(t, _)| *t != Target::Project(Some(0)))
            .filter(|_| {
                self.dragged
                    .peek()
                    .as_ref()
                    .is_some_and(|d| d.source.current())
            });
        if *self.over.peek() != target {
            self.over.set(target);
        }
    }
}
const MOVE_FAILURE: &str = "Couldn't move the chat.";

/// Moves a chat into a project from its options menu: the same acknowledged
/// write as dropping it on the project.
pub(crate) fn move_to_project(app: Signal<AppState>, chat: SidebarChat, project: usize) {
    let revision = app.peek().projects.chat_order_revision;
    let drag = Drag {
        source: run_view::capture(app),
        chat,
        revision,
    };
    submit(drag, Target::Project(Some(project)), None);
}

/// `rejected_order` records a refused reorder; a project move never reorders.
fn submit(drag: Drag, target: Target, rejected_order: Option<RejectedOrder>) {
    if !drag.source.current() {
        return;
    }
    let mut app = drag.source.app;
    if app.peek().chat.conversation_pending || app.peek().projects.pending.is_some() {
        return;
    }
    let project = match target {
        Target::Project(project) | Target::Before(_, project) | Target::After(_, project) => {
            project
        }
    };
    let moving = project != drag.chat.project_id;
    if !moving && matches!(target, Target::Project(_)) {
        return;
    }
    if moving
        && (project == Some(0)
            || (drag.source.chat_id == drag.chat.id as i64
                && crate::features::projects::blocker(&app.peek()).is_some()))
    {
        crate::features::notice::show(app, MOVE_FAILURE);
        return;
    }
    if matches!(target, Target::Before(id, _) | Target::After(id, _) if id == drag.chat.id) {
        return;
    }
    crate::features::notice::withdraw(app, MOVE_FAILURE);
    app.write().chat.conversation_pending = true;
    drag.source.clone().spawn(async move {
        let result = async {
            let endpoint = drag.source.endpoint()?;
            if moving {
                endpoint
                    .move_chat(ChatProjectChange {
                        chat_id: drag.chat.id as i64,
                        project_id: project.map(|id| id as i64),
                        expected_project_id: drag.chat.project_id.map(|id| id as i64),
                    })
                    .await?;
                if !drag.source.authority_current() {
                    return Err(ClientError::StaleContext);
                }
                // Membership and order are separately acknowledged writes. Keep the
                // confirmed move even if a concurrent reorder is rejected.
                apply_project(&drag, project);
            }
            match target {
                Target::Project(_) => Ok(None),
                _ => {
                    let (anchor_id, after) = match target {
                        Target::Before(id, _) => (id, false),
                        Target::After(id, _) => (id, true),
                        _ => unreachable!(),
                    };
                    let revision = endpoint
                        .place_chat(ChatPlacement {
                            chat_id: drag.chat.id as i64,
                            anchor_id: anchor_id as i64,
                            after,
                            revision: drag.revision,
                        })
                        .await;
                    if let (Some(mut rejected_order), true) = (
                        rejected_order,
                        matches!(revision, Err(ClientError::Conflict))
                            && drag.source.authority_current(),
                    ) {
                        if let Some(owner) = drag.source.identity() {
                            let authority = app.peek().chat_sessions.authority.clone();
                            if let Ok(mut rejected) = rejected_order.try_write() {
                                *rejected = Some((owner.clone(), authority, drag.revision));
                            }
                        }
                    }
                    Ok::<_, ClientError>(Some(revision?))
                }
            }
        }
        .await;
        if !drag.source.authority_current() {
            return;
        }
        let failure = match &result {
            Err(ClientError::Refused { message, .. }) => Some(message.clone()),
            Err(error) if *error != ClientError::StaleContext => Some(MOVE_FAILURE.into()),
            _ => None,
        };
        app.with_mut(|state| {
            state.chat.conversation_pending = false;
            match result {
                Ok(revision) => {
                    if let Some(revision) = revision {
                        state.projects.chat_order_revision = revision;
                        if let Target::Before(anchor, _) | Target::After(anchor, _) = target {
                            place_cached(
                                &mut state.projects.chats,
                                drag.chat.id,
                                anchor,
                                matches!(target, Target::After(..)),
                            );
                        }
                    }
                    crate::features::projects::state::invalidate_chat_list_epoch(state);
                }
                Err(ClientError::Conflict) => {
                    crate::features::projects::state::invalidate_chat_list_epoch(state);
                }
                Err(_) => {}
            }
        });
        if let Some(message) = failure.filter(|_| drag.source.runtime_current()) {
            crate::features::notice::show(app, &message);
        }
    });
}

fn place_cached(rows: &mut Vec<SidebarChat>, id: usize, anchor: usize, after: bool) {
    if id == anchor || !rows.iter().any(|r| r.id == anchor) {
        return;
    }
    let Some(index) = rows.iter().position(|r| r.id == id) else {
        return;
    };
    let row = rows.remove(index);
    let Some(index) = rows.iter().position(|r| r.id == anchor) else {
        return;
    };
    rows.insert(index + usize::from(after), row);
}

fn apply_project(drag: &Drag, project: Option<usize>) {
    let current = drag.source.file_current();
    let mut app = drag.source.app;
    app.with_mut(|state| {
        if let Some(chat) = state
            .projects
            .chats
            .iter_mut()
            .find(|c| c.id == drag.chat.id && c.project_id == drag.chat.project_id)
        {
            chat.project_id = project;
        }
        crate::features::projects::state::invalidate_chat_list_epoch(state);
        if current
            && drag.source.chat_id == drag.chat.id as i64
            && state.chat.pinned_project_id == drag.chat.project_id
        {
            state.chat.pinned_project_id = project;
            crate::features::projects::restore_chat_directory(state);
            state.chat.attachment_epoch = state.chat.attachment_epoch.wrapping_add(1);
            state.chat.draft_activity.edited();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn acknowledged_move_updates_the_original_chat_after_a_model_edit() {
        fn root() -> Element {
            let relay = crate::features::authority_retirement::provide();
            crate::features::authority_retirement::provide_root_authority(&relay.capture());
            let mut app = use_signal(|| {
                let mut state = AppState::default();
                state.auth.binding = Some(kanto_contracts::identity::SessionBinding {
                    runtime_id: "a".repeat(32),
                    principal_id: "alice".into(),
                    session_id: "b".repeat(64),
                });
                state.chat.selected_chat = 7;
                state.chat.pinned_project_id = Some(1);
                state.projects.selected_id = Some("old-dir".into());
                state
            });
            use_hook(move || {
                let drag = Drag {
                    source: run_view::capture(app),
                    chat: SidebarChat {
                        id: 7,
                        title: "Project notes".into(),
                        project_id: Some(1),
                    },
                    revision: 0,
                };
                assert!(drag.source.current());
                app.write().runtime.selection_epoch = Default::default();
                assert!(!drag.source.current());
                apply_project(&drag, None);
                let state = app.peek();
                assert_eq!(state.chat.pinned_project_id, None);
                assert_eq!(state.projects.selected_id, None);
                assert_eq!(state.chat.attachment_epoch, 1);
            });
            rsx! {}
        }
        VirtualDom::new(root).rebuild_in_place();
    }

    #[test]
    fn failed_move_shows_one_toast() {
        fn root() -> Element {
            let relay = crate::features::authority_retirement::provide();
            crate::features::authority_retirement::provide_root_authority(&relay.capture());
            let app = use_signal(|| {
                let mut state = AppState::default();
                state.auth.binding = Some(kanto_contracts::identity::SessionBinding {
                    runtime_id: "a".repeat(32),
                    principal_id: "alice".into(),
                    session_id: "b".repeat(64),
                });
                state.projects.chats.push(SidebarChat {
                    id: 7,
                    title: "Project notes".into(),
                    project_id: None,
                });
                state
            });
            use_context_provider(|| app);
            let organizer = provide();
            use_hook(move || {
                assert!(organizer.begin(7, 0));
                organizer.finish(Target::Project(Some(1)));
            });
            rsx! { crate::features::notice::NoticeHost { app } }
        }
        let mut dom = VirtualDom::new(root);
        dom.rebuild_in_place();
        dom.render_immediate_to_vec();
        let html = dioxus::ssr::render(&dom);
        assert_eq!(html.matches("class=\"kanto-toast\"").count(), 1);
        assert!(html.contains("Couldn&#39;t move the chat."), "{html}");
    }

    #[test]
    fn feedback_only_belongs_to_the_hovered_surface_and_clears_on_cancel() {
        fn fixture() -> Element {
            let mut organizer = provide();
            use_hook(move || {
                let target = Target::Before(7, Some(1));
                organizer.over.set(Some((target, ScopeId(10))));
                assert!(organizer.hovering(target, ScopeId(10)));
                assert!(!organizer.hovering(target, ScopeId(11)));
                assert!(!organizer.hovering(Target::Before(7, None), ScopeId(10)));
                organizer.cancel();
                assert!(!organizer.hovering(target, ScopeId(10)));
            });
            rsx! {}
        }
        VirtualDom::new(fixture).rebuild_in_place();
    }
}
