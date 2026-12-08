//! Switching this terminal between this computer and its paired machines.
//! Switching never stops, moves, saves or resubmits work. A machine left with
//! drafts or running work keeps those tabs open out of view, still updating,
//! and they come back when the user switches back. A failed connection
//! changes nothing.
use super::*;
use crate::connection::{self, Opened, Target};
use std::sync::Arc;

pub(super) const THIS_COMPUTER: &str = "This computer";
/// How often the current machine is checked for quiet recovery.
const CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(15);

/// The connection attempt's answer, applied on the terminal's own event loop.
pub(super) struct Reply {
    /// The machine that was asked for; `None` is this computer.
    target: Option<String>,
    label: String,
    result: Result<Opened, String>,
}

/// The current machine's answer to a reachability check.
pub(super) struct Check {
    pending: Arc<()>,
    reachable: bool,
}

#[derive(Default)]
pub(super) struct MachineCheck {
    last: Option<std::time::Instant>,
    pending: Option<Arc<()>>,
    /// A deliberate retry can report a rejection in the machine picker.
    asked: bool,
}

fn machine_key(target: &Target) -> Option<String> {
    match target {
        Target::ThisComputer { .. } => None,
        Target::Paired { machine } => Some(machine.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_client::connection::ResourceContext;
    use kanto_contracts::{conversations::browse::ChatGroup, runs::access::AccessScope};

    fn session(runtime: &str) -> Session {
        Session::new(
            HttpConnection::new("http://127.0.0.1:1", "fixture")
                .unwrap()
                .into(),
            ResourceContext {
                runtime_id: runtime.into(),
                principal_id: "owner".into(),
                project_directory_id: None,
            },
        )
    }

    fn app() -> TuiApp {
        TuiApp::new(TuiState {
            connection: session("local"),
            runtime: None,
            no_color: false,
            access: None,
            codemode: kanto_contracts::configuration::Codemode::Only,
        })
    }

    #[test]
    fn remote_command_consumes_only_its_own_text_and_preserves_undo() {
        let mut app = app();
        app.selected_mut().editor.insert("/remote");
        app.handle_command("/remote").unwrap();
        assert!(app.selected().editor.text().is_empty());
        app.selected_mut().editor.undo();
        assert_eq!(app.selected().editor.text(), "/remote");
        app.selected_mut().editor.set("unsent 日本");
        app.handle_command("/remote").unwrap();
        assert_eq!(app.selected().editor.text(), "unsent 日本");
    }

    fn remote() -> Reply {
        Reply {
            target: Some("paired".into()),
            label: "Build box".into(),
            result: Ok(Opened {
                session: session("remote"),
                target: Target::Paired {
                    machine: "paired".into(),
                },
                label: "Build box".into(),
            }),
        }
    }

    #[test]
    fn switching_shows_the_new_machine_and_resets_project_navigation() {
        let mut app = app();
        app.sidebar.visible = true;
        app.sidebar.group = ChatGroup::Project(42);
        app.sidebar.group_title = Some("Local project".into());
        app.sidebar.remember();
        app.machine_completion(remote()).unwrap();
        assert_eq!(app.state.connection.context().runtime_id, "remote");
        assert_eq!(app.paired_machine.as_deref(), Some("paired"));
        assert_eq!(app.machine_footer(), ("Build box".to_owned(), false));
        assert!(app.sidebar.visible);
        assert_eq!(app.sidebar.group, ChatGroup::All);
        assert!(app.sidebar.group_title.is_none());
        assert!(app.sidebar.back.is_empty());
        // Nothing was unfinished, so the old machine's tabs were closed.
        assert!(app.left_machines.is_empty());
        assert_eq!(app.sessions.states().count(), 1);
    }

    #[test]
    fn a_draft_stays_on_its_machine_and_comes_back_when_switching_back() {
        let mut app = app();
        app.selected_mut().editor.insert("unsent 日本");
        app.machine_completion(remote()).unwrap();
        assert_eq!(app.state.connection.context().runtime_id, "remote");
        assert!(app.selected().editor.text().is_empty());
        // The local draft is kept, out of view, with its own machine's session.
        assert_eq!(app.machines_with_open_tabs(), vec![None]);
        assert_eq!(app.sessions.states().count(), 2);
        let tabs = app
            .sessions
            .tabs(&app.state.connection, settings::resources);
        assert_eq!(tabs.len(), 1, "only the current machine's tabs are shown");

        // Going back needs no new connection and shows the same draft.
        app.switch_machine(None);
        assert_eq!(app.state.connection.context().runtime_id, "local");
        assert_eq!(app.selected().editor.text(), "unsent 日本");
        assert_eq!(app.paired_machine, None);
        assert!(
            app.left_machines.is_empty(),
            "the clean remote tab was closed"
        );
        assert_eq!(app.sessions.states().count(), 1);
    }

    #[test]
    fn selection_only_composers_survive_machine_switches_without_becoming_dirty() {
        for startup in [None, Some(AccessScope::FullAccess)] {
            let mut app = app();
            app.state.access = startup;
            let original = app.selected_id();
            let expected = ComposerContext {
                selected_access: Some(AccessScope::ReadOnly),
                provider: Some("openai".into()),
                account: Some("exact-account".into()),
                model: Some("exact-model".into()),
                agent: Some("coding".into()),
                ..Default::default()
            };
            app.selected_mut().context = expected.clone();
            let owner = app.state.connection.context();
            assert!(!app
                .sessions
                .scope_blockers(&owner.runtime_id, &owner.principal_id, settings::resources)
                .any());
            app.machine_completion(remote()).unwrap();
            app.switch_machine(None);
            assert_eq!(app.selected_id(), original);
            assert_eq!(app.selected().context, expected);
            assert!(app.selected().editor.is_empty());
            assert!(app.selected().pending().is_none());
        }
    }

    #[test]
    fn switching_back_returns_to_the_tab_that_was_selected() {
        let mut app = app();
        let first = app.selected_id();
        app.selected_mut().editor.insert("first draft");
        let session = app.state.connection.clone();
        app.sessions
            .fresh_draft(
                &session,
                (
                    ChatView::new(&session, false, &Default::default()),
                    WorkbenchOwner::default(),
                ),
            )
            .unwrap();
        app.selected_mut().editor.insert("second draft");
        app.sessions.activate(first, &session).unwrap();

        app.machine_completion(remote()).unwrap();
        let remote_tab = app.selected_id();
        app.selected_mut().editor.insert("remote draft");
        app.switch_machine(None);
        assert_eq!(app.selected_id(), first);
        assert_eq!(app.selected().editor.text(), "first draft");
        assert_eq!(app.sessions.states().count(), 3);

        app.switch_machine(Some("paired".into()));
        assert_eq!(app.selected_id(), remote_tab);
        assert_eq!(app.selected().editor.text(), "remote draft");
        app.switch_machine(None);
        assert_eq!(app.selected_id(), first);
        assert_eq!(app.selected().editor.text(), "first draft");
        assert_eq!(app.sessions.states().count(), 3);
    }

    #[test]
    fn an_unreachable_machine_changes_nothing_and_is_marked_for_retry() {
        let mut app = app();
        app.selected_mut().editor.insert("keep me");
        app.open_picker(PickerKind::Machines.into(), false).unwrap();
        let tab = app.selected_id();
        app.machine_completion(Reply {
            target: Some("paired".into()),
            label: "Build box".into(),
            result: Err("HTTP 503: secret internal details".into()),
        })
        .unwrap();
        assert_eq!(app.state.connection.context().runtime_id, "local");
        assert_eq!(app.selected().editor.text(), "keep me");
        assert_eq!(app.unreachable, vec![Some("paired".to_owned())]);
        assert_eq!(app.selected_id(), tab);
        assert_eq!(app.paired_machine, None);
        assert_eq!(
            app.selected().transcript.palette.status(),
            "Couldn't switch to Build box."
        );
        assert_eq!(app.selected().transcript.status, "idle");
        for width in [80, 120] {
            let text = crate::tui::test_support::screen_rows(&mut app, width, 24).join("\n");
            assert_eq!(text.matches("Couldn't switch to Build box.").count(), 1);
            assert!(!text.contains("HTTP 503"));
            println!("MACHINE switch-{width}\n{text}\nEND MACHINE");
        }
        app.close_picker();
        app.open_picker(PickerKind::Commands.into(), false).unwrap();
        assert!(!app
            .selected()
            .transcript
            .palette
            .status()
            .contains("Couldn't"));
        app.open_picker(PickerKind::Machines.into(), false).unwrap();
        assert!(!app
            .selected()
            .transcript
            .palette
            .status()
            .contains("Couldn't"));
        // A later successful connection clears the mark.
        app.selected_mut().editor.clear();
        app.machine_completion(remote()).unwrap();
        assert!(app.unreachable.is_empty());
    }

    #[test]
    fn machine_checks_are_quiet_except_for_a_requested_reconnect_rejection() {
        let mut app = app();
        app.machine_completion(remote()).unwrap();
        app.selected_mut().transcript.status.clear();
        app.selected_mut().editor.insert("keep me");
        let tab = app.selected_id();
        fn pending_check(app: &mut TuiApp, reachable: bool) -> Check {
            let pending = Arc::new(());
            app.machine_check.pending = Some(pending.clone());
            Check { pending, reachable }
        }
        let old = pending_check(&mut app, false);
        let check = pending_check(&mut app, false);
        app.machine_check_completion(check);
        assert_eq!(app.machine_footer(), ("Build box".to_owned(), true));
        assert!(app.selected().transcript.status.is_empty());
        for width in [80, 120] {
            let text = crate::tui::test_support::screen_rows(&mut app, width, 24).join("\n");
            println!("MACHINE quiet-{width}\n{text}\nEND MACHINE");
        }
        // Choosing the current machine again retries instead of switching.
        app.switch_machine(Some("paired".into()));
        assert_eq!(app.state.connection.context().runtime_id, "remote");
        let check = pending_check(&mut app, false);
        app.machine_check_completion(check);
        assert_eq!(
            app.selected().transcript.palette.status(),
            "Couldn't reconnect."
        );
        for width in [80, 120] {
            let text = crate::tui::test_support::screen_rows(&mut app, width, 24).join("\n");
            assert_eq!(text.matches("Couldn't reconnect.").count(), 1);
            println!("MACHINE reconnect-{width}\n{text}\nEND MACHINE");
        }
        let check = pending_check(&mut app, true);
        app.machine_check_completion(old);
        assert!(app.machine_check.pending.is_some());
        assert_eq!(app.machine_footer(), ("Build box".to_owned(), true));
        app.machine_check_completion(check);
        assert_eq!(app.machine_footer(), ("Build box".to_owned(), false));
        assert_eq!(app.selected_id(), tab);
        assert_eq!(app.selected().editor.text(), "keep me");
        assert!(app.selected().transcript.status.is_empty());
        for width in [80, 120] {
            let text = crate::tui::test_support::screen_rows(&mut app, width, 24).join("\n");
            println!("MACHINE recovered-{width}\n{text}\nEND MACHINE");
        }
        assert!(app.selected().transcript.palette.status().is_empty());
        assert!(app.unreachable.is_empty());
    }

    #[test]
    fn someone_who_only_uses_this_computer_sees_no_machine_in_the_footer() {
        let mut app = app();
        assert_eq!(app.machine_footer(), (String::new(), false));
        app.known_machines = true;
        assert_eq!(app.machine_footer(), ("This computer".to_owned(), false));
    }
}

impl TuiApp {
    pub(super) fn switch_machine(&mut self, target: Option<String>) {
        if self.machine_switch_pending {
            return;
        }
        if !self
            .selected_mut()
            .transcript
            .palette
            .machine_feedback(None)
        {
            if self
                .open_picker(PickerKind::Machines.into(), false)
                .is_err()
            {
                return;
            }
        }
        self.selected_mut().transcript.focus = FocusTarget::Overlay;
        if target == self.paired_machine {
            if self.unreachable.contains(&target) {
                self.machine_check.asked = true;
                self.check_machine();
            } else {
                self.close_picker();
            }
            return;
        }
        if self.external_editor_request.is_some() {
            self.selected_mut()
                .transcript
                .palette
                .machine_feedback(Some("Finish the editor change, then try again.".into()));
            return;
        }
        // A machine left with unfinished tabs is still open: go straight back.
        if let Some(index) = self
            .left_machines
            .iter()
            .position(|(opened, _)| machine_key(&opened.target) == target)
        {
            if self.can_leave() {
                let (opened, tab) = self.left_machines.remove(index);
                let label = opened.label.clone();
                if self.enter_machine(opened, Some(tab)).is_err() {
                    let _ = self.open_picker(PickerKind::Machines.into(), false);
                    self.selected_mut()
                        .transcript
                        .palette
                        .machine_feedback(Some(format!("Couldn't switch to {label}.")));
                }
            }
            return;
        }
        let name = match &target {
            None => THIS_COMPUTER.to_owned(),
            Some(id) => connection::find_paired(id)
                .map(|saved| saved.profile.label)
                .unwrap_or_else(|_| "machine".into()),
        };
        let Some(runtime) = self.state.runtime.clone() else {
            self.selected_mut()
                .transcript
                .palette
                .machine_feedback(Some(format!("Couldn't switch to {name}.")));
            return;
        };
        self.machine_switch_pending = true;
        let sender = self.sender.clone();
        runtime.spawn(async move {
            let result = match target.as_deref() {
                Some(machine) => connection::paired(machine).await,
                None => connection::this_computer().await,
            }
            .map_err(|error| error.to_string());
            let _ = sender.send(Completion::Machine(Reply {
                target,
                label: name,
                result,
            }));
        });
    }

    pub(super) fn machine_completion(&mut self, reply: Reply) -> anyhow::Result<()> {
        self.machine_switch_pending = false;
        match reply.result {
            Err(_) => {
                if !self.unreachable.contains(&reply.target) {
                    self.unreachable.push(reply.target);
                }
                self.selected_mut()
                    .transcript
                    .palette
                    .machine_feedback(Some(format!("Couldn't switch to {}.", reply.label)));
            }
            Ok(opened) => {
                self.unreachable.retain(|machine| machine != &reply.target);
                if self.can_leave() {
                    let label = opened.label.clone();
                    if self.enter_machine(opened, None).is_err() {
                        let _ = self.open_picker(PickerKind::Machines.into(), false);
                        self.selected_mut()
                            .transcript
                            .palette
                            .machine_feedback(Some(format!("Couldn't switch to {label}.")));
                    }
                }
            }
        }
        Ok(())
    }

    /// The editor-settings save is the one write that can't be left behind.
    fn can_leave(&mut self) -> bool {
        if self.editor_preferences.blocks_retirement() {
            self.selected_mut()
                .transcript
                .palette
                .machine_feedback(Some("Finish the editor change, then try again.".into()));
            return false;
        }
        true
    }

    fn current_target(&self) -> Target {
        match &self.paired_machine {
            Some(machine) => Target::Paired {
                machine: machine.clone(),
            },
            None => Target::ThisComputer {
                installation_id: self.installed_local_runtime.clone().unwrap_or_default(),
            },
        }
    }

    /// Show `opened` in this terminal. The machine being left keeps any tab that
    /// still has a draft, running work or next-run choices.
    /// `return_to` is the tab that was selected when this machine was left.
    fn enter_machine(&mut self, opened: Opened, return_to: Option<TabId>) -> anyhow::Result<()> {
        self.close_picker();
        let old = self.state.connection.context().clone();
        let kept =
            self.sessions
                .scope_blockers(&old.runtime_id, &old.principal_id, settings::resources);
        let choices = self.sessions.states().any(|state| {
            let context = state.session().context();
            context.runtime_id == old.runtime_id
                && context.principal_id == old.principal_id
                && state.context != ComposerContext::default()
        });
        if kept.any() || choices {
            let left = Opened {
                session: self.state.connection.clone(),
                target: self.current_target(),
                label: self.machine_label.clone(),
            };
            self.left_machines.push((left, self.selected_id()));
        } else {
            let retired: Vec<_> = self
                .sessions
                .states()
                .filter(|state| {
                    let context = state.session().context();
                    context.runtime_id == old.runtime_id && context.principal_id == old.principal_id
                })
                .map(|state| state.id())
                .collect();
            for tab in retired {
                if let Some(pane) = self
                    .sessions
                    .get_mut(tab)
                    .and_then(|chat| chat.workbench.pane.as_mut())
                {
                    let cleanup = pane.retire_language();
                    self.close_retired_language(cleanup);
                }
            }
            self.sessions
                .retire_scope(&old.runtime_id, &old.principal_id, settings::resources)?;
        }
        let returning = self.sessions.states().any(|state| {
            state
                .session()
                .reply(Ok(()))
                .into_current(&opened.session)
                .is_ok()
        });
        let back = return_to.filter(|tab| self.sessions.activate(*tab, &opened.session).is_ok());
        let draft = match back {
            Some(tab) => tab,
            None => self.sessions.new_draft(&opened.session, || {
                (
                    ChatView::new(&opened.session, self.state.no_color, &self.device),
                    WorkbenchOwner::default(),
                )
            })?,
        };
        if !returning {
            if let Some(state) = self.sessions.get_mut(draft) {
                state.context.selected_access = self.state.access;
            }
        }
        let left = std::mem::replace(&mut self.machine_label, opened.label);
        let (paired_machine, installed_local_runtime) = match opened.target {
            Target::ThisComputer { installation_id } => {
                (None, Some(installation_id).filter(|id| !id.is_empty()))
            }
            Target::Paired { machine } => (Some(machine), None),
        };
        self.state.connection = opened.session;
        self.editor_preferences = Default::default();
        self.paired_machine = paired_machine;
        self.installed_local_runtime = installed_local_runtime;
        self.known_machines = true;
        self.close_confirmation = None;
        self.machine_check = MachineCheck::default();
        // Project IDs and navigation requests belong to the previous runtime.
        let visible = self.sidebar.visible;
        self.sidebar = sidebar::Sidebar::default();
        self.sidebar.visible = visible;
        let now = &self.machine_label;
        self.status(if kept.any() {
            format!(
                "On {now}. Drafts and running work on {left} stay there; switch back to see them."
            )
        } else {
            format!("On {now}.")
        });
        self.refresh_active_browser_profiles()?;
        Ok(())
    }

    /// The footer's machine text: empty for someone who only uses this computer.
    pub(super) fn machine_footer(&self) -> (String, bool) {
        let offline = self.unreachable.contains(&self.paired_machine);
        let text = if offline || self.paired_machine.is_some() || self.known_machines {
            self.machine_label.clone()
        } else {
            String::new()
        };
        (text, offline)
    }

    /// Machines (other than the current one) whose tabs are still open here.
    pub(super) fn machines_with_open_tabs(&self) -> Vec<Option<String>> {
        self.left_machines
            .iter()
            .map(|(opened, _)| machine_key(&opened.target))
            .collect()
    }

    pub(super) fn poll_machine_check(&mut self) {
        let check = &self.machine_check;
        if check.pending.is_some() || check.last.is_some_and(|at| at.elapsed() < CHECK_INTERVAL) {
            return;
        }
        self.check_machine();
    }

    /// Ask the current machine who we are; only "can't reach it" counts as lost.
    fn check_machine(&mut self) {
        let Some(runtime) = self.state.runtime.clone() else {
            return;
        };
        if self.machine_check.pending.is_some() {
            return;
        }
        let pending = Arc::new(());
        self.machine_check.last = Some(std::time::Instant::now());
        self.machine_check.pending = Some(pending.clone());
        let session = self.state.connection.clone();
        let sender = self.sender.clone();
        runtime.spawn(async move {
            use kanto_client::identity::IdentityConnection;
            let result = session.connection().auth_status().await;
            let _ = sender.send(Completion::MachineCheck(Check {
                pending,
                reachable: !matches!(result, Err(ClientError::Offline)),
            }));
        });
    }

    pub(super) fn machine_check_completion(&mut self, check: Check) {
        if !self
            .machine_check
            .pending
            .as_ref()
            .is_some_and(|pending| Arc::ptr_eq(pending, &check.pending))
        {
            return;
        }
        let asked = std::mem::take(&mut self.machine_check.asked);
        self.machine_check.pending = None;
        let target = &self.paired_machine;
        let was_unreachable = self.unreachable.contains(target);
        if check.reachable {
            self.unreachable.retain(|machine| machine != target);
            if was_unreachable {
                // Lists read while it was away may have failed; read them again.
                self.sidebar.owner = None;
                self.load_chat_titles();
                self.selected_mut()
                    .transcript
                    .palette
                    .machine_feedback(None);
            }
        } else {
            if !was_unreachable {
                self.unreachable.push(target.clone());
            }
            if asked {
                self.selected_mut()
                    .transcript
                    .palette
                    .machine_feedback(Some("Couldn't reconnect.".into()));
            }
        }
    }
}
