//! Project selection belongs to the chat, including the lock while files or a run use it.
use super::*;
use kanto_contracts::projects::{ProjectDirectory, ProjectSelection, ProjectTarget};

/// The web's words for a send held until the access it will run with is known.
pub(super) const ACCESS_WAITS: &str = "Wait for your default access setting.";

impl ChatView {
    pub(crate) fn start_in_project(&mut self, target: ProjectTarget, cx: &mut Context<Self>) {
        self.select_project(target, cx);
    }

    /// A new chat with nothing in it yet takes a project in place.
    pub(crate) fn is_blank(&self) -> bool {
        self.chat_id.is_none() && self.rows.is_empty()
    }

    pub(super) fn load_projects(&mut self, cx: &mut Context<Self>) {
        if self.tasks.projects.is_some() {
            return;
        }
        self.load_remembered_access(true, cx);
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            match connection.projects().await {
                Ok(projects) => Ok(projects),
                Err(_) => {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    connection.projects().await
                }
            }
        });
        self.tasks.projects = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |chat, cx| chat.on_projects(result, cx))
                .ok();
        }));
    }

    /// The access last picked in each project, read with the project list and once for a new
    /// chat. A failed read is quiet and asked again.
    pub(super) fn load_remembered_access(&mut self, again: bool, cx: &mut Context<Self>) {
        let machine = self.session.last_chat_key();
        if !access_memory::ask(&machine, again) {
            return;
        }
        if !cx.has_global::<net::Runtime>() {
            // Nothing can read here (an app without the network runtime): the read counts as
            // failed and the default stands in.
            access_memory::loaded(&machine, None);
            return;
        }
        let connection = self.session.connection.clone();
        net::run(
            cx,
            async move {
                connection
                    .remembered_access()
                    .await
                    .map_err(|error| error.to_string())
            },
            move |_, result, cx| {
                let read = result.is_ok();
                access_memory::loaded(&machine, result.ok());
                if read {
                    access_memory::announce(cx);
                }
            },
        );
    }

    /// The remembered levels were read. A chat with no messages, not started by a bot and
    /// whose access wasn't picked by hand takes its place's level, so one opened before the
    /// read never keeps a default wider than what was picked there.
    pub(super) fn follow_remembered_access(&mut self, cx: &mut Context<Self>) {
        let settled =
            self.chat_id.is_none() || (!self.loading && !self.load_failed && self.project_ready);
        if self.access_set
            || !settled
            || self.project_changing()
            || !self.activity.is_empty()
            || self.started_by.is_some()
            || self.pending_bot.is_some()
            || self.run.is_some()
            || self.sending()
        {
            return;
        }
        let scope = self.remembered_access();
        if scope != self.access {
            self.apply_access(scope, cx);
        }
    }

    /// A chat's first send waits for the remembered levels, so it never runs wider than what
    /// was picked here before. A level picked by hand, or the chat's own saved one, doesn't
    /// wait, nor does a bot's chat. A failed read settles it too: the default stands in.
    pub(super) fn first_send_waits_for_access(&mut self, cx: &mut Context<Self>) -> bool {
        let machine = self.session.last_chat_key();
        if self.access_set
            || !self.activity.is_empty()
            || self.started_by.is_some()
            || self.pending_bot.is_some()
            || access_memory::settled(&machine)
        {
            return false;
        }
        self.load_remembered_access(false, cx);
        // Only a read that has begun holds the send; one that couldn't start settled at once.
        if access_memory::settled(&machine) {
            return false;
        }
        crate::toast::show(ACCESS_WAITS, cx);
        true
    }

    /// The key the chat's access is remembered under: its project's directory id, None for Chat.
    pub(super) fn access_key(&self) -> Option<String> {
        self.project_folder.as_ref().map(|(id, _)| id.clone())
    }

    /// The access a new chat where this one is starts with.
    pub(super) fn remembered_access(&self) -> AccessScope {
        access_memory::access_for(&self.session.last_chat_key(), self.access_key().as_deref())
    }

    /// Chat's path for a chat that has no folder of its own yet: where chats with no project
    /// work on this machine. Asked once; a failed read shows no path and is asked again on the
    /// next open.
    pub(super) fn load_temp_folder(&mut self, cx: &mut Context<Self>) {
        if self.scratch.is_some() || self.temp_folder.is_some() || self.asking_temp_folder {
            return;
        }
        self.asking_temp_folder = true;
        let connection = self.session.connection.clone();
        net::run(
            cx,
            async move {
                connection
                    .temp_folder()
                    .await
                    .map_err(|error| error.to_string())
            },
            |chat, result, cx| {
                chat.asking_temp_folder = false;
                if let Ok(path) = result {
                    chat.temp_folder = Some(path);
                    chat.sync_composer(cx);
                }
            },
        );
    }

    fn on_projects(
        &mut self,
        result: Result<Vec<ProjectDirectory>, ClientError>,
        cx: &mut Context<Self>,
    ) {
        self.tasks.projects = None;
        match result {
            Ok(projects) => {
                self.projects = Some(projects);
                self.projects_failed = false;
            }
            Err(_) => self.projects_failed = self.projects.is_none(),
        }
        self.sync_composer(cx);
        // A request names its project once the names are here.
        self.feed_changed(cx);
    }

    pub(super) fn project_loading(&self) -> bool {
        self.loading || !self.project_ready
    }

    pub(super) fn project_changing(&self) -> bool {
        self.project_changes.contains(&self.chat_id)
    }

    pub(super) fn select_project(&mut self, target: ProjectTarget, cx: &mut Context<Self>) {
        if self.project_loading() || self.load_failed || self.project_changing() || self.creating {
            return;
        }
        if self.run.is_some() || self.sending() || !self.chips().is_empty() {
            self.on_project_selection(Err(ClientError::Conflict), cx);
            return;
        }
        let epoch = self.epoch;
        let chat_id = self.chat_id;
        let connection = self.session.connection.clone();
        self.project_changes.insert(chat_id);
        self.cancel_worktree_selection();
        self.tasks.worktrees = None;
        self.sync_composer(cx);
        let request = net::spawn(
            cx,
            async move { connection.open_project(target, chat_id).await },
        );
        cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |chat, cx| {
                chat.project_changes.remove(&chat_id);
                if chat.chat_id != chat_id {
                    return;
                }
                if chat.epoch != epoch {
                    if let Some(chat_id) = chat_id {
                        chat.load(chat_id, cx);
                    }
                    return;
                }
                chat.on_project_selection(result, cx);
                if std::mem::take(&mut chat.project_reload_pending) {
                    if let Some(chat_id) = chat_id {
                        chat.load(chat_id, cx);
                    }
                }
                chat.reconcile_if_pending(cx);
            })
            .ok();
        })
        .detach();
    }

    fn on_project_selection(
        &mut self,
        result: Result<ProjectSelection, ClientError>,
        cx: &mut Context<Self>,
    ) {
        let place_before = self.access_key();
        match result {
            Ok(selection) => {
                let project_id = selection.record.as_ref().map(|record| record.id);
                let project_changed = self.project_id != project_id;
                self.project_id = project_id;
                self.project_made_by = selection
                    .record
                    .as_ref()
                    .and_then(|record| record.made_by.clone());
                self.project_name = selection.record.map(|record| record.title).or_else(|| {
                    selection
                        .directory
                        .as_ref()
                        .map(|directory| directory.label.clone())
                });
                self.project_folder = selection
                    .directory
                    .as_ref()
                    .map(|directory| (directory.id.clone(), directory.path.clone()));
                self.folder = selection.directory.map(|directory| directory.id);
                // An empty chat takes the access last picked in the project it moves into.
                if self.access_key() != place_before
                    && self.activity.is_empty()
                    && self.started_by.is_none()
                    && self.pending_bot.is_none()
                {
                    let scope = self.remembered_access();
                    self.access_set = false;
                    if scope != self.access {
                        self.apply_access(scope, cx);
                    }
                }
                self.worktree = None;
                self.worktrees = None;
                self.tasks.worktrees = None;
                self.tasks.branch = None;
                self.branch = None;
                self.load_branch(cx);
                if self.folder.is_none() {
                    if let Some(chat_id) = self.chat_id {
                        self.load_chat_folder(chat_id, cx);
                    }
                }
                if project_changed {
                    self.load_thumbnails(0..self.rows.len(), cx);
                }
                self.sync_sidebar(cx);
                self.composer
                    .update(cx, |composer, cx| composer.project_selected(cx));
            }
            Err(_) => crate::toast::show("Couldn't switch the project.", cx),
        }
        self.sync_composer(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};

    #[gpui::test]
    fn a_late_read_narrows_every_new_chat_without_a_hand_pick(cx: &mut TestAppContext) {
        use kanto_contracts::{projects::RememberedAccess, runs::access::AccessScope};
        super::super::tests::network(cx);
        let open = |cx: &mut TestAppContext| {
            cx.new(|cx| ChatView::new(super::super::tests::session(), cx))
        };
        let (first, second, picked, bot) = (open(cx), open(cx), open(cx), open(cx));
        cx.run_until_parked();
        let default = first.read_with(cx, |chat, _| chat.access);
        let machine = first.read_with(cx, |chat, _| chat.session.last_chat_key());
        // Opened before the read: each starts at the default.
        assert_eq!(second.read_with(cx, |chat, _| chat.access), default);
        picked.update(cx, |chat, cx| chat.set_access(AccessScope::FullAccess, cx));
        bot.update(cx, |chat, _| chat.started_by = Some("helper".into()));
        // The pick's write settles (it fails quietly here), then the read arrives.
        access_memory::written(&machine);
        access_memory::loaded(
            &machine,
            Some(RememberedAccess {
                chat: Some(AccessScope::ReadOnly),
                projects: Default::default(),
            }),
        );
        cx.update(access_memory::announce);
        cx.run_until_parked();
        assert_eq!(
            first.read_with(cx, |chat, _| chat.access),
            AccessScope::ReadOnly
        );
        assert_eq!(
            second.read_with(cx, |chat, _| chat.access),
            AccessScope::ReadOnly
        );
        assert_eq!(
            picked.read_with(cx, |chat, _| chat.access),
            AccessScope::FullAccess
        );
        assert_eq!(bot.read_with(cx, |chat, _| chat.access), default);
        // A chat whose own saved level loaded keeps it.
        first.update(cx, |chat, _| chat.access_set = true);
        second.update(cx, |chat, _| chat.access = AccessScope::AutoReview);
        access_memory::loaded(
            &machine,
            Some(RememberedAccess {
                chat: Some(AccessScope::WorkspaceWrite),
                projects: Default::default(),
            }),
        );
        cx.update(access_memory::announce);
        cx.run_until_parked();
        assert_eq!(
            first.read_with(cx, |chat, _| chat.access),
            AccessScope::ReadOnly
        );
        assert_eq!(
            second.read_with(cx, |chat, _| chat.access),
            AccessScope::WorkspaceWrite
        );
    }

    #[gpui::test]
    fn a_first_send_waits_for_the_remembered_access_and_a_failed_read_frees_it(
        cx: &mut TestAppContext,
    ) {
        super::super::tests::network(cx);
        let open = |cx: &mut TestAppContext| {
            cx.new(|cx| ChatView::new(super::super::tests::unread_session("unread"), cx))
        };
        let (plain, picked, bot) = (open(cx), open(cx), open(cx));
        let machine = plain.read_with(cx, |chat, _| chat.session.last_chat_key());
        let default = plain.read_with(cx, |chat, _| chat.access);
        // The read is out (so the gate doesn't start another one here).
        assert!(access_memory::ask(&machine, false));
        plain.update(cx, |chat, cx| {
            assert!(chat.first_send_waits_for_access(cx));
            assert_eq!(crate::toast::shown(cx).as_deref(), Some(ACCESS_WAITS));
        });
        // A level picked by hand, or a bot's chat, sends at once.
        picked.update(cx, |chat, cx| {
            chat.access_set = true;
            assert!(!chat.first_send_waits_for_access(cx));
        });
        bot.update(cx, |chat, cx| {
            chat.started_by = Some("helper".into());
            assert!(!chat.first_send_waits_for_access(cx));
        });
        // The read fails: the default stands in and the composer isn't stuck.
        access_memory::loaded(&machine, None);
        cx.update(access_memory::announce);
        cx.run_until_parked();
        plain.update(cx, |chat, cx| {
            assert!(!chat.first_send_waits_for_access(cx));
            assert_eq!(chat.access, default);
        });
    }

    #[gpui::test]
    fn without_the_network_runtime_a_first_send_goes_at_the_default(cx: &mut TestAppContext) {
        super::super::tests::toasts(cx);
        let session = super::super::tests::unread_session("no-network");
        let machine = session.last_chat_key();
        let chat = cx.new(|cx| ChatView::new(session, cx));
        chat.update(cx, |chat, cx| {
            let default = chat.access;
            assert!(!chat.first_send_waits_for_access(cx));
            assert!(access_memory::settled(&machine));
            assert_eq!(chat.access, default);
            assert!(crate::toast::shown(cx).is_none());
        });
    }

    #[gpui::test]
    fn project_switch_does_not_start_while_the_chat_is_loading(cx: &mut TestAppContext) {
        let chat = cx.new(|cx| ChatView::new(super::super::tests::session(), cx));
        chat.update(cx, |chat, cx| {
            chat.chat_id = Some(7);
            chat.loading = true;
            chat.select_project(ProjectTarget::Default, cx);
            assert!(!chat.project_changing());
        });
    }

    #[gpui::test]
    fn failed_project_list_read_retains_catalog_quietly(cx: &mut TestAppContext) {
        super::super::tests::toasts(cx);
        let chat = cx.new(|cx| ChatView::new(super::super::tests::session(), cx));
        chat.update(cx, |chat, cx| {
            let directory = ProjectDirectory {
                id: "directory".into(),
                label: "Research".into(),
                path: "/research".into(),
                record_id: Some(7),
            };
            chat.on_projects(Ok(vec![directory.clone()]), cx);
            chat.on_projects(Err(ClientError::Offline), cx);
            assert_eq!(chat.projects, Some(vec![directory]));
            assert!(crate::toast::shown(cx).is_none());
        });
    }

    #[gpui::test]
    fn rejected_project_choice_keeps_membership_and_says_so_in_the_toast(cx: &mut TestAppContext) {
        super::super::tests::toasts(cx);
        let chat = cx.new(|cx| ChatView::new(super::super::tests::session(), cx));
        chat.update(cx, |chat, cx| {
            chat.project_id = Some(7);
            chat.on_project_selection(Err(ClientError::Rejected(409)), cx);
            assert_eq!(chat.project_id, Some(7));
            assert_eq!(
                crate::toast::shown(cx).as_deref(),
                Some("Couldn't switch the project.")
            );
        });
    }
}
