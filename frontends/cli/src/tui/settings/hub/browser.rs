//! Saved browser profile settings for the selected machine, not browser access grants.
use super::{
    rows::{Control, Row},
    *,
};
use crate::tui::{Completion, RequestKind, TuiApp};
use kanto_client::browser_sessions::BrowserSessionConnection;
use kanto_contracts::browser::{
    BrowserProfileChange, BrowserProfileName, BrowserProfiles, BrowserResult, ChangeBrowserProfiles,
};

const SANDBOX: &str = "Sandbox (signed out)";
const ADD_ERROR: &str = "Couldn't add the profile.";
const DEFAULT_ERROR: &str = "Couldn't change the default profile.";
const AGENT_ERROR: &str = "Couldn't change the Agent profile.";
const LOAD_ERROR: &str = "Couldn't load profiles.";
const ADD_LOAD_ERROR: &str = "Couldn't load profiles. Press F5 to retry.";

#[derive(Default)]
pub(super) struct State {
    roster: Option<BrowserProfiles>,
    reading: bool,
    writing: Option<Id>,
    needs_refresh: bool,
    load_failed: bool,
}

impl State {
    pub(super) fn saving(&self) -> bool {
        self.writing.is_some()
    }

    fn busy(&self) -> bool {
        self.reading || self.saving()
    }

    fn editable(&self) -> Option<&BrowserProfiles> {
        self.roster
            .as_ref()
            .filter(|_| !self.busy() && !self.needs_refresh && !self.load_failed)
    }

    pub(super) fn rows(&self) -> Vec<Row> {
        let control = |row: Row| {
            if self.editable().is_none() {
                row.locked()
            } else {
                row
            }
        };
        let mut rows = vec![
            Row::read("Profiles", ""),
            Row::note("Each keeps its own cookies and sign-ins", ""),
            control(Row::new(Id::BrowserAdd, "Add profile", "", Control::Action)),
        ];
        if self.load_failed {
            rows.push(Row::new(
                Id::BrowserReload,
                "Reload profiles",
                "",
                Control::Action,
            ));
        }
        if let Some(roster) = &self.roster {
            rows.extend(roster.profiles.iter().map(|profile| {
                let detail = if profile.id == roster.default_profile {
                    "Default"
                } else {
                    " "
                };
                Row::read(&profile.name, detail)
            }));
            let label = |id: &str| {
                roster
                    .profiles
                    .iter()
                    .find(|profile| profile.id == id)
                    .map(|profile| profile.name.as_str())
            };
            rows.push(control(Row::new(
                Id::BrowserDefault,
                "Default profile",
                label(&roster.default_profile).unwrap_or_default(),
                Control::Choice,
            )));
            rows.push(Row::read("Agents", ""));
            rows.push(control(
                Row::new(
                    Id::BrowserAgent,
                    "Agent profile",
                    roster
                        .agent_profile
                        .as_deref()
                        .and_then(label)
                        .unwrap_or(SANDBOX),
                    Control::Choice,
                )
                .hint("Where agents browse unless a bot or project picks another"),
            ));
        }
        rows
    }

    pub(super) fn options(&self, id: &Id) -> Vec<Opt> {
        let mut options = Vec::new();
        if let Some(roster) = &self.roster {
            if *id == Id::BrowserAgent {
                options.push(Opt {
                    value: String::new(),
                    label: SANDBOX.into(),
                    hint: None,
                });
            }
            options.extend(roster.profiles.iter().map(|profile| Opt {
                value: profile.id.clone(),
                label: profile.name.clone(),
                hint: None,
            }));
        }
        options
    }

    fn create_request(&self, name: BrowserProfileName<'_>) -> Option<ChangeBrowserProfiles> {
        let roster = self.editable()?;
        Some(ChangeBrowserProfiles {
            expected_revision: roster.revision,
            change: BrowserProfileChange::Create {
                name: name.as_str().into(),
            },
        })
    }

    fn request(&self, change: BrowserProfileChange) -> Option<ChangeBrowserProfiles> {
        let roster = self.editable()?;
        let exists = |id: &str| roster.profiles.iter().any(|profile| profile.id == id);
        let allowed = match &change {
            BrowserProfileChange::SetDefault { id } => id != &roster.default_profile && exists(id),
            BrowserProfileChange::SetAgent { id } => {
                id != &roster.agent_profile && id.as_deref().is_none_or(exists)
            }
            _ => false,
        };
        allowed.then(|| ChangeBrowserProfiles {
            expected_revision: roster.revision,
            change,
        })
    }
}

type RosterReply = Result<BrowserResult<BrowserProfiles>, ClientError>;

pub(in crate::tui) enum Reply {
    Load(RosterReply),
    Save(Id, RosterReply),
}

fn clear_errors(hub: &mut Owner) {
    for id in [Id::BrowserAdd, Id::BrowserDefault, Id::BrowserAgent] {
        hub.clear_error(&id);
    }
}

impl TuiApp {
    pub(in crate::tui) fn refresh_active_browser_profiles(&mut self) -> anyhow::Result<()> {
        let hub = &self.selected().transcript.settings.hub;
        if hub.visible && hub.section() == Section::Browser && hub.browser.needs_refresh {
            self.load_browser_profiles()?;
        }
        Ok(())
    }

    pub(super) fn load_browser_profiles(&mut self) -> anyhow::Result<()> {
        if self.selected().transcript.settings.hub.browser.busy() {
            return Ok(());
        }
        let owner = self
            .sessions
            .capture_request(self.selected_id(), RequestKind::Mutation)?;
        let hub = &mut self.selected_mut().transcript.settings.hub;
        hub.browser.reading = true;
        hub.browser.needs_refresh = false;
        hub.browser.load_failed = false;
        hub.clear_error(&Id::BrowserReload);
        let sender = self.sender.clone();
        if let Some(runtime) = self.state.runtime.clone() {
            runtime.spawn(async move {
                let view = owner.session.connection().browser_profiles().await;
                let _ = sender.send(Completion::BrowserProfiles(owner, Reply::Load(view)));
            });
        } else {
            self.browser_profiles_reply(owner, Reply::Load(Err(ClientError::Offline)));
        }
        Ok(())
    }

    pub(super) fn browser_activate(&mut self, id: Id) -> anyhow::Result<()> {
        if id == Id::BrowserReload {
            return self.load_browser_profiles();
        }
        let hub = &mut self.selected_mut().transcript.settings.hub;
        let Some(roster) = hub.browser.editable() else {
            return Ok(());
        };
        let default = roster.default_profile.clone();
        let agent = roster.agent_profile.clone().unwrap_or_default();
        clear_errors(hub);
        match id {
            Id::BrowserAdd => hub.open_text(id, "Add profile", "", false),
            Id::BrowserDefault => {
                hub.open_choice(id, "Default profile", Some(&default));
            }
            Id::BrowserAgent => {
                hub.open_choice(id, "Agent profile", Some(&agent));
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn add_browser_profile(&mut self, name: String) -> anyhow::Result<()> {
        let Ok(name) = BrowserProfileName::parse(&name) else {
            self.selected_mut()
                .transcript
                .settings
                .hub
                .text_error(ADD_ERROR);
            return Ok(());
        };
        let hub = &mut self.selected_mut().transcript.settings.hub;
        if hub.browser.load_failed {
            hub.text_error(ADD_LOAD_ERROR);
        }
        let request = hub.browser.create_request(name);
        self.save_browser_profile(Id::BrowserAdd, request)
    }

    pub(super) fn browser_choose(&mut self, id: Id, value: String) -> anyhow::Result<()> {
        let change = match id {
            Id::BrowserDefault => BrowserProfileChange::SetDefault { id: value },
            Id::BrowserAgent => BrowserProfileChange::SetAgent {
                id: (!value.is_empty()).then_some(value),
            },
            _ => return Ok(()),
        };
        let request = self
            .selected()
            .transcript
            .settings
            .hub
            .browser
            .request(change);
        self.save_browser_profile(id, request)
    }

    fn save_browser_profile(
        &mut self,
        id: Id,
        request: Option<ChangeBrowserProfiles>,
    ) -> anyhow::Result<()> {
        let Some(request) = request else {
            return Ok(());
        };
        let owner = self
            .sessions
            .capture_request(self.selected_id(), RequestKind::Mutation)?;
        let hub = &mut self.selected_mut().transcript.settings.hub;
        hub.browser.writing = Some(id.clone());
        clear_errors(hub);
        let sender = self.sender.clone();
        if let Some(runtime) = self.state.runtime.clone() {
            runtime.spawn(async move {
                let view = owner
                    .session
                    .connection()
                    .change_browser_profiles(request)
                    .await;
                let _ = sender.send(Completion::BrowserProfiles(owner, Reply::Save(id, view)));
            });
        } else {
            self.browser_profiles_reply(owner, Reply::Save(id, Err(ClientError::Offline)));
        }
        Ok(())
    }

    pub(in crate::tui) fn browser_profiles_reply(&mut self, owner: RequestOwner, reply: Reply) {
        let refresh = self.sessions.with_request(&owner, |chat| {
            let hub = &mut chat.transcript.settings.hub;
            match reply {
                Reply::Load(view) if hub.browser.reading => {
                    hub.browser.reading = false;
                    match view {
                        Ok(Ok(view)) => {
                            hub.clear_error(&Id::BrowserReload);
                            hub.browser.load_failed = false;
                            hub.browser.roster = Some(view);
                            if let Some(Modal::Text {
                                id: Id::BrowserAdd,
                                error,
                                error_scroll,
                                ..
                            }) = hub.modal.as_mut()
                            {
                                if error.as_deref() == Some(ADD_LOAD_ERROR) {
                                    *error = None;
                                    *error_scroll = 0;
                                }
                            }
                        }
                        Ok(Err(_)) | Err(_) => {
                            hub.browser.load_failed = true;
                            hub.set_error(Id::BrowserReload, LOAD_ERROR.into());
                        }
                    }
                    false
                }
                Reply::Save(id, result) if hub.browser.writing.as_ref() == Some(&id) => {
                    hub.browser.writing = None;
                    if let Ok(Ok(view)) = result {
                        clear_errors(hub);
                        hub.clear_error(&Id::BrowserReload);
                        hub.browser.roster = Some(view);
                        hub.browser.load_failed = false;
                        hub.browser.needs_refresh = false;
                        if matches!(
                            hub.modal(),
                            Some(Modal::Text {
                                id: Id::BrowserAdd,
                                ..
                            })
                        ) {
                            hub.set_modal(None);
                        }
                        return false;
                    }
                    hub.browser.needs_refresh = true;
                    match id {
                        Id::BrowserAdd
                            if matches!(
                                hub.modal(),
                                Some(Modal::Text {
                                    id: Id::BrowserAdd,
                                    ..
                                })
                            ) =>
                        {
                            hub.text_error(ADD_ERROR)
                        }
                        Id::BrowserDefault => hub.set_error(id, DEFAULT_ERROR.into()),
                        Id::BrowserAgent => hub.set_error(id, AGENT_ERROR.into()),
                        _ => hub.set_error(id, ADD_ERROR.into()),
                    }
                    true
                }
                _ => false,
            }
        });
        let _ = self.sessions.finish_request(&owner);
        // Refresh after an ambiguous failure or changed roster; never repeat a write.
        if refresh == Some(true) && self.selected_id() == owner.tab {
            let _ = self.refresh_active_browser_profiles();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::{
        test_support::{dump_terminal_scene, screen},
        tests::app,
    };
    use kanto_contracts::browser::SavedBrowserProfile;

    fn owner(app: &mut TuiApp) -> RequestOwner {
        app.sessions
            .capture_request(app.selected_id(), RequestKind::Mutation)
            .unwrap()
    }

    fn capture(app: &mut TuiApp, name: &str) {
        if let Some(dir) = std::env::var_os("KANTO_TUI_DUMP_DIR") {
            dump_terminal_scene(std::path::Path::new(&dir), name, app);
        }
    }

    fn state(app: &mut TuiApp) -> &mut State {
        &mut app.selected_mut().transcript.settings.hub.browser
    }

    #[test]
    fn dump_scenes_browser_profiles_add_default_and_agent_use_acknowledged_roster() {
        let mut app = app();
        app.open_settings_hub(Section::Browser).unwrap();
        state(&mut app).reading = true;
        let request = owner(&mut app);
        app.browser_profiles_reply(request, Reply::Load(Err(ClientError::Offline)));
        assert!(screen(&mut app, 80, 24).contains(LOAD_ERROR));
        let mut roster = BrowserProfiles {
            revision: 1,
            profiles: vec![SavedBrowserProfile {
                folder_path: None,
                id: "personal".into(),
                name: "Personal".into(),
                agent_grant: kanto_contracts::browser::BrowserGrant::None,
            }],
            default_profile: "personal".into(),
            agent_profile: None,
        };
        state(&mut app).reading = true;
        let request = owner(&mut app);
        app.browser_profiles_reply(request, Reply::Load(Ok(Ok(roster.clone()))));
        assert!(screen(&mut app, 100, 32).contains(SANDBOX));
        capture(&mut app, "settings-browser-profiles");

        for (row, change, error, editor, pending, failed, applied) in [
            (
                Id::BrowserAdd,
                BrowserProfileChange::Create {
                    name: "Work".into(),
                },
                ADD_ERROR,
                "settings-browser-add",
                "settings-browser-adding",
                "settings-browser-add-error",
                "settings-browser-added",
            ),
            (
                Id::BrowserDefault,
                BrowserProfileChange::SetDefault { id: "work".into() },
                DEFAULT_ERROR,
                "settings-browser-default-picker",
                "settings-browser-default-saving",
                "settings-browser-default-error",
                "settings-browser-default-saved",
            ),
            (
                Id::BrowserAgent,
                BrowserProfileChange::SetAgent {
                    id: Some("work".into()),
                },
                AGENT_ERROR,
                "settings-browser-agent-picker",
                "settings-browser-agent-saving",
                "settings-browser-agent-error",
                "settings-browser-agent-saved",
            ),
        ] {
            app.browser_activate(row.clone()).unwrap();
            capture(&mut app, editor);
            if row != Id::BrowserAdd {
                app.selected_mut().transcript.settings.hub.set_modal(None);
            }
            let build = |state: &State| match &change {
                BrowserProfileChange::Create { name } => {
                    state.create_request(BrowserProfileName::parse(name).unwrap())
                }
                _ => state.request(change.clone()),
            };
            let request = build(state(&mut app)).unwrap();
            assert_eq!(request.expected_revision, roster.revision);
            assert_eq!(request.change, change);

            state(&mut app).writing = Some(row.clone());
            assert!(build(state(&mut app)).is_none());
            assert_eq!(
                state(&mut app)
                    .rows()
                    .into_iter()
                    .filter(|row| row.selectable() && !row.enabled)
                    .map(|row| row.id)
                    .collect::<Vec<_>>(),
                [Id::BrowserAdd, Id::BrowserDefault, Id::BrowserAgent]
            );
            capture(&mut app, pending);
            let request = owner(&mut app);
            app.browser_profiles_reply(
                request,
                Reply::Save(row.clone(), Err(ClientError::Offline)),
            );
            assert!(state(&mut app).editable().is_none());
            assert!(screen(&mut app, 100, 32).contains(error));
            capture(&mut app, failed);

            roster.revision += 1;
            match change {
                BrowserProfileChange::Create { name } => {
                    roster.profiles.push(SavedBrowserProfile {
                        folder_path: None,
                        id: "work".into(),
                        name,
                        agent_grant: kanto_contracts::browser::BrowserGrant::None,
                    })
                }
                BrowserProfileChange::SetDefault { id } => roster.default_profile = id,
                BrowserProfileChange::SetAgent { id } => roster.agent_profile = id,
                _ => unreachable!(),
            }
            state(&mut app).writing = Some(row.clone());
            let request = owner(&mut app);
            app.browser_profiles_reply(request, Reply::Save(row, Ok(Ok(roster.clone()))));
            assert_eq!(state(&mut app).roster.as_ref(), Some(&roster));
            assert!(!screen(&mut app, 80, 24).contains(error));
            capture(&mut app, applied);
        }
        assert_eq!(
            state(&mut app)
                .request(BrowserProfileChange::SetAgent { id: None })
                .unwrap()
                .expected_revision,
            4
        );
    }
}
